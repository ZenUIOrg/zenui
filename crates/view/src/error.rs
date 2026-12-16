use std::fmt;

use zenui_core::model::{FieldId, RowId, StoreError, StoreId};
use zenui_core::{Fatal, PanicInfo, RowKey, ValueError};

use crate::{HandlerError, ReadFault};

/// 挂载、factory 展开与组件 setup 的返回类型；`Err` 携带 typed
/// [`MountError`]。
pub type MountResult<T> = Result<T, MountError>;

/// 挂载、factory 与结构结算的 typed 失败。
///
/// 非穷尽：新增运行时阶段会带来新的失败模式；下游匹配必须保留通配分支。
#[non_exhaustive]
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MountError {
    /// 组件缺少所需 prop；`#[component]` 生成代码按参数名构造，载荷是
    /// prop 名。
    MissingProp(&'static str),
    /// 当前阶段禁止该操作，例如只读阶段写入或在禁止阶段创建资源。
    Context {
        /// 被拒绝的操作名。
        operation: &'static str,
        /// 拒绝发生时所在的 runtime 阶段。
        phase: Phase,
    },
    /// 行字段读取失败；[`FieldError`] 区分已删除行、缺失业务键与未注册
    /// 字段。
    Field(FieldError),
    /// 绑定读取失败；turn 报告里写作 `TurnError::FieldFault`，Delivery 批次
    /// 报告里保留同一 typed [`ReadFault`]。
    Read(ReadFault),
    /// 行集解析出重复业务键；`For` 在任何行挂载之前拒绝，已提交的行映射
    /// 保留。
    DuplicateKey,
    /// 同一个元素声明了同一种事件处理器；第二个槽永远不会运行。
    DuplicateHandler(&'static str),
    /// 数据属性构造器收到了语义键；载荷是词汇登记的 canonical 属性名。
    /// 语义必须经 `semantic_role`、`semantic_label`、`semantic_state` 或
    /// `semantic_text` 进入视图计划。
    SemanticAttribute(&'static str),
    /// 类型化语义属性的值与语义键不匹配；载荷是 canonical 属性名。
    SemanticValue(&'static str),
    /// 元素引用绑定被拒绝；载荷是固定的开发者消息，例如引用属于另一个
    /// runtime、已在挂载前释放，或已达单个引用的存活绑定上限。
    ElementRef(&'static str),
    /// 生命周期事实槽的位置不合法；载荷是槽名与固定原因。
    ///
    /// 锚点槽只能位于声明了元素 `anchor` 关系的锚定 `overlay` 根；窗口框架、
    /// 虚拟锚点、普通元素或缺少关系的根都在挂载时显式拒绝，不静默忽略。
    FactSlot {
        /// 槽名，例如 `anchorvisibility`。
        slot: &'static str,
        /// 固定的开发者原因。
        reason: &'static str,
    },
    /// 锚定 overlay 漏接必需的锚点事实槽；载荷是槽名与固定原因。
    ///
    /// 锚定 overlay 根必须同时声明 `on:anchorvisibility` 与 `on:anchorlost`；
    /// 确实不跟随锚点的装饰性浮层用 `anchor-facts="none"` 显式 opt-out。
    MissingFactSlots {
        /// 缺失的槽名，例如 `anchorvisibility`。
        slot: &'static str,
        /// 固定的开发者原因。
        reason: &'static str,
    },
    /// 写事务或字段写入被拒；[`WriteError`] 区分值校验、上下文门与模型
    /// 拒绝。
    Write(WriteError),
    /// Store 拒绝的读取或投影。
    Store(StoreError),
    /// Signal/Memo 隐式创建被拒绝：无 owner、禁用的阶段或 owner cleanup 中。
    Creation(CreationError),
    /// 行集来自另一个 Store；`ForSource` 的 store 与它不匹配。
    WrongStore {
        /// `For` 当前使用的 Store。
        expected: StoreId,
        /// 行集实际归属的 Store。
        found: StoreId,
    },
    /// 行 factory 返回 `Err`；拟议行已释放，旧行映射保留。
    FactoryFailed(Box<MountError>),
    /// 行 factory panic；拟议行已释放，旧行映射保留。
    FactoryPanicked(PanicInfo),
    /// 结构 staging 的 factory 尝试写入；写入门已拒绝，拟议结构不提交。
    StructureWriteRejected {
        /// 被结构 staging 拒绝的写入操作名。
        operation: &'static str,
    },
    /// 任务交付批次失败；载荷是固定的开发者消息，例如关闭确认未显示或
    /// 结果类型不匹配。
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
    /// 组件或挂载入口以固定标签拒绝；标签标识失败的组件或操作位置。
    Component(&'static str),
    /// 部件上下文只能合并进元素节点；载荷是固定原因。
    PartApply(&'static str),
    /// 样式校验、动态 `class` 解析或样式集驻留失败（不 panic）。
    Style(StyleMountError),
    /// 应用 setup 的前置条件不满足；载荷是固定的开发者消息。
    Setup(&'static str),
    /// 用户闭包 panic 已被 contain；运行时状态已恢复，调用方可继续。
    ///
    /// containment 依赖 `panic = "unwind"` 构建。
    Panic(PanicInfo),
}

impl MountError {
    /// 构造 [`MountError::MissingProp`]；供 `#[component]` 的 prop 解包使用。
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
            Self::SemanticAttribute(name) => write!(
                f,
                "`{name}` is a semantic attribute; construct it with the typed semantic builders"
            ),
            Self::SemanticValue(name) => write!(
                f,
                "semantic attribute `{name}` has a value type that does not match its key"
            ),
            Self::ElementRef(message) => f.write_str(message),
            Self::FactSlot { slot, reason } => {
                write!(f, "`on:{slot}` cannot be placed here: {reason}")
            }
            Self::MissingFactSlots { slot, reason } => {
                write!(f, "`on:{slot}` is required here: {reason}")
            }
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
            Self::PartApply(reason) => write!(f, "part context rejected: {reason}"),
            Self::Style(error) => write!(f, "style error: {error}"),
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

/// 挂载或动态 `class` 刷新阶段的样式校验、下沉与驻留失败（不 panic）。
#[derive(Clone, PartialEq, Eq, Debug)]
#[non_exhaustive]
pub enum StyleMountError {
    /// 动态 `class` 包含未在 Tailwind 词表与当前作用域表声明的 token（列出全部非法 token）。
    UnknownClasses {
        /// 全部未识别/未声明的 class token（按出现顺序去重）。
        tokens: Vec<String>,
    },
    /// 样式表、动态 `class` 或 inline 声明触发了能力矩阵拒绝。
    Capability {
        /// 触发拒绝的目标描述。
        target: String,
        /// 人类可读的拒绝说明。
        message: String,
    },
    /// 样式解析、下沉或类型化内联降级失败。
    Parse(String),
    /// 样式集或编译表驻留池达到容量上限。
    Capacity(&'static str),
}

impl fmt::Display for StyleMountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownClasses { tokens } => {
                write!(f, "unknown class tokens: {}", tokens.join(", "))
            }
            Self::Capability { target, message } => {
                write!(f, "capability rejected `{target}`: {message}")
            }
            Self::Parse(message) => f.write_str(message),
            Self::Capacity(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for StyleMountError {}

impl From<StyleMountError> for MountError {
    fn from(error: StyleMountError) -> Self {
        Self::Style(error)
    }
}

impl From<CreationError> for MountError {
    fn from(error: CreationError) -> Self {
        Self::Creation(error)
    }
}

/// 运行时阶段；挂载期、绑定期、memo 计算、事件派发与任务交付各有独立规则。
///
/// 这是 runtime 的执行阶段，不是 [`zenui_core::Phase`] 的事务阶段：后者描述
/// 模型事务的开始与提交，不能与本类型互换。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// 空闲：没有挂载、事件或刷新正在执行。
    Idle,
    /// 挂载期：组件 setup、根/窗口 factory 与结构 factory 的展开。
    Setup,
    /// 绑定求值与结构刷新，包括 `Show`/`For` 分支和行 factory。
    Binding,
    /// memo 计算；只读，隐式创建与写入被拒绝。
    Memo,
    /// 事件处理器运行期间。
    Event,
    /// 任务交付批次的 continuation 运行期间。
    Delivery,
}

/// Signal/Memo 创建被拒绝的 typed 原因。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CreationError {
    /// 当前线程没有安装 ZenUI runtime；显式 owner 的创建入口返回它，
    /// 隐式入口在同样情形下仍是调用契约 panic。
    NoRuntime,
    /// 隐式创建需要当前 owner；事件处理器与 `menu_state` 回调没有当前
    /// owner。任务交付把任务 owner 设为当前 owner，因此走
    /// [`CreationError::ForbiddenPhase`] 而不是本变体。memo 计算按发生位置
    /// 区分：flush 期间的计算没有 owner，返回本变体；挂载作用域内（例如
    /// 结构 factory 读取 memo）的计算仍有 owner，返回 `ForbiddenPhase`。
    NoOwner {
        /// 隐式创建被拒绝时所在的 runtime 阶段。
        phase: Phase,
    },
    /// 当前 owner 存在，但该阶段不允许隐式创建：memo 计算（挂载作用域内
    /// 仍有当前 owner，例如结构 factory 读取 memo）与任务交付（任务 owner
    /// 被设为当前 owner）。事件处理器没有当前 owner，走
    /// [`CreationError::NoOwner`] 而不是本变体。需要资源时用
    /// `signal_in`/`memo_in` 显式给出 owner。
    ForbiddenPhase {
        /// 隐式创建被拒绝时所在的 runtime 阶段。
        phase: Phase,
    },
    /// owner cleanup 正在运行；创建被拒绝（写入另按 Context 错误上报）。
    Cleanup,
    /// 显式 `Owner` 属于另一个 runtime。
    WrongRuntime,
    /// 显式 `Owner` 已释放；旧 owner 身份不能把资源挂到新 owner 上。
    StaleOwner,
}

impl fmt::Display for CreationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntime => {
                f.write_str("Signal/Memo creation requires an installed ZenUI runtime")
            }
            Self::NoOwner { phase } => {
                write!(
                    f,
                    "Signal/Memo creation requires an owner (phase {phase:?})"
                )
            }
            Self::ForbiddenPhase { phase } => write!(
                f,
                "Signal/Memo creation is not allowed during {phase:?}; use signal_in/memo_in with an explicit Owner"
            ),
            Self::Cleanup => {
                f.write_str("Signal/Memo creation is not allowed during owner cleanup")
            }
            Self::WrongRuntime => f.write_str("the owner belongs to another ZenUI Runtime"),
            Self::StaleOwner => f.write_str("the owner has already been released"),
        }
    }
}

impl std::error::Error for CreationError {}

/// 行字段读取失败的 typed 原因。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FieldError {
    /// Todo accessor 记录的业务键已不存在；键以 [`RowKey`] 保留，
    /// 与旧 `TodoId` 的 `raw()` 值相同。
    Missing(RowKey),
    /// 通用行身份已删除或代际失效。
    MissingRow(RowId),
    /// 该 Store 的 schema 未注册这个字段。
    UnknownField {
        /// 未注册字段所属的 Store。
        store: StoreId,
        /// 没有在该 Store schema 中注册的字段身份。
        field: FieldId,
    },
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(id) => write!(f, "row {} is no longer live", id.raw()),
            Self::MissingRow(row) => write!(f, "row {row:?} is no longer live"),
            Self::UnknownField { store, field } => {
                write!(f, "store {store:?} has no field {}", field.index())
            }
        }
    }
}

impl std::error::Error for FieldError {}

/// 写事务、字段写入与上下文门拒绝的 typed 原因。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WriteError {
    /// 事务内部不变量被破坏；表示调用方违反事务/阶段契约，而不是可重试
    /// 的用户值错误。
    Fatal(Fatal),
    /// 提交前可拒绝的值错误：无效句柄、模型拒绝、阶段违规或调用方中止。
    Rejected(ValueError),
    /// Todo accessor 记录的业务键已不存在；键以 [`RowKey`] 保留。
    Missing(RowKey),
    /// 通用行 Store 拒绝的写事务（重复键、键变更、非法顺序等）。
    Model(StoreError),
    /// 当前阶段禁止写入。
    Context {
        /// 被拒绝的写入操作名。
        operation: &'static str,
        /// 拒绝发生时所在的 runtime 阶段。
        phase: Phase,
    },
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fatal(error) => write!(f, "{error}"),
            Self::Rejected(error) => write!(f, "{error}"),
            Self::Missing(id) => write!(f, "row {} is no longer live", id.raw()),
            Self::Model(error) => write!(f, "{error}"),
            Self::Context { operation, phase } => {
                write!(f, "{operation} is not allowed during {phase:?}")
            }
        }
    }
}

impl std::error::Error for WriteError {}

impl From<Fatal> for WriteError {
    fn from(error: Fatal) -> Self {
        Self::Fatal(error)
    }
}

impl From<ValueError> for WriteError {
    fn from(error: ValueError) -> Self {
        Self::Rejected(error)
    }
}
