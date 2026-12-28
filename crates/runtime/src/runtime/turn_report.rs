//! runtime turn 报告与错误格式化方法。

use super::turn::turn_error_from_mount;
use super::*;

impl TurnOutcome {
    /// 处理器是否消费了事件；消费停止后续捕获/冒泡阶段与全部默认动作。
    ///
    /// 它不表示模型事务是否成功，后者由 [`TurnReport::errors`] 表达。
    pub const fn consumed(self) -> bool {
        self.consumed
    }

    /// 处理器是否请求阻止默认动作；只跳过默认，不停止事件传播。
    pub const fn prevent_default(self) -> bool {
        self.prevent_default
    }
}

impl TurnBudget {
    /// 默认预算：处理器 1024、窗口/会话请求 64、结构/焦点结算 8 轮。
    ///
    /// 超限后不再运行用户处理器或接受请求，已执行写入保留，turn 报告记录
    /// [`TurnError::BudgetExceeded`]。
    pub const DEFAULT: Self = Self {
        handlers: 1024,
        window_requests: 64,
        structure_rounds: 8,
    };
}

impl PendingError {
    pub(super) fn into_turn_error(self) -> TurnError {
        match self.result {
            PendingResult::HandlerFailed(error) => TurnError::HandlerFailed(error),
            PendingResult::HandlerPanicked(panic) => TurnError::HandlerPanicked(panic),
            PendingResult::Mount(error) => turn_error_from_mount(error),
        }
    }

    pub(super) fn into_mount_error(self) -> MountError {
        match self.result {
            PendingResult::HandlerFailed(error) => MountError::HandlerFailed(error),
            PendingResult::HandlerPanicked(panic) => MountError::HandlerPanicked(panic),
            PendingResult::Mount(error) => error,
        }
    }
}

impl fmt::Display for ReactiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Context { operation, phase } => {
                write!(f, "{operation} is not allowed during {phase:?}")
            }
            Self::Write(error) => write!(f, "{error}"),
            Self::DuplicateKey => f.write_str("duplicate For key before interface publication"),
            Self::Store(error) => write!(f, "{error}"),
            Self::WrongStore { expected, found } => write!(
                f,
                "For rows belong to store {found:?}, expected {expected:?}"
            ),
        }
    }
}

impl std::error::Error for ReactiveError {}

impl fmt::Display for TurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HandlerFailed(error) => write!(f, "handler failed: {error}"),
            Self::HandlerPanicked(panic) => write!(f, "handler panicked: {panic}"),
            Self::Reactive(error) => write!(f, "reactive failure: {error}"),
            Self::FactoryFailed(error) => write!(f, "factory failed: {error}"),
            Self::FactoryPanicked(panic) => write!(f, "factory panicked: {panic}"),
            Self::CleanupPanicked(panic) => write!(f, "cleanup panicked: {panic}"),
            Self::StructureWriteRejected => f.write_str("a structure turn rejected a UI write"),
            Self::FieldFault(error) => write!(f, "field read failed: {error}"),
            Self::Creation(error) => write!(f, "reactive creation rejected: {error}"),
            Self::CloseConfirmationNotShown { window, key } => write!(
                f,
                "window {key} kept close request {:?} without a visible confirmation window",
                window
            ),
            Self::BudgetExceeded(budget) => write!(
                f,
                "turn budget exceeded (handlers {}, window requests {}, structure rounds {})",
                budget.handlers, budget.window_requests, budget.structure_rounds
            ),
            Self::Schedule(fault) => write!(f, "{fault}"),
        }
    }
}

impl std::error::Error for TurnError {}

impl TurnReport {
    /// 本 turn 的 flow 结果；宿主据此决定是否执行原生默认动作。
    pub const fn outcome(&self) -> TurnOutcome {
        self.outcome
    }

    /// 本 turn 遇到的错误，按发生顺序。
    ///
    /// 这是 turn 的唯一错误通道：元素/窗口/焦点/组合处理器、factory、flush、
    /// 结构写入拒绝、绑定读取失败与预算超限都进入这里；入口返回的 typed
    /// 错误只表达目标级拒绝。一次多树 flush 的每棵失败树都在其中。
    pub fn errors(&self) -> &[TurnError] {
        &self.errors
    }

    /// 本 turn 是否没有错误。
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// 本 turn 中焦点、caret/selection 与组合的变化；宿主据此申请显露。
    pub const fn reveal(&self) -> RevealFlags {
        self.reveal
    }

    /// 本 turn 是否改变了已提交的呈现。
    ///
    /// 判定依据是本 turn 收尾实际提交的帧，而不是命令形状：提交帧在焦点、
    /// 文本值、caret/anchor/selection、preedit 或结构上与 turn 前不同，或
    /// 处理器写下了随收尾提交的可见状态时置位。文本输入的整体替换与文本
    /// 编辑都比较完整帧：绑定丢弃的替换/编辑只有连 caret/selection 都还原
    /// 时才静默，等值替换移动到末尾的 caret 仍算变化；重复提交相同的
    /// preedit 本身不改变帧；其收尾 flush 若发布了别处保留的帧，仍按已
    /// 提交帧差置位。空的 keydown、未移动的焦点遍历本身、
    /// 无写入的处理器、等值写入、没有已挂载消费者的写入与被受控绑定重新
    /// 对齐的本地默认不置位；但这些 turn 的收尾 flush 若发布了早先失败
    /// turn 保留的帧，仍按已提交帧差置位。焦点/失焦/遍历命令同样只看提交
    /// 后的呈现：重复聚焦当前控件本身不移动焦点，收尾提交的保留帧仍会
    /// 置位，提交帧相同的等值对齐保持静默。
    ///
    /// 收尾在提交 revision **之后**才返回错误（失败的 Show/For 工厂或绑定
    /// 读写）时，新帧已经进入呈现，仍然按提交的帧差置位；已提交帧与 turn
    /// 开始相同（等值对齐）且没有写入证据时保持静默。刷新之前失败的收尾
    /// （settle/fault/写错误）没有运行值阶段，也没有新帧，不置位。
    ///
    /// 比较基线是宿主看到的上一次提交，而不是派发前的本地帧。刷新之前
    /// 失败的 turn 会保留未发布的组合移除、文本编辑或复选切换，值阶段的
    /// 模型写入也可能等到之后的收尾才发布；真正提交这些帧的 turn 按提交
    /// 置位，即使变化在被处理或编辑的元素之外（包括另一个窗口的树）。
    /// `reveal` 也只来自同一份已提交影子：普通 turn 与焦点命令都不再用
    /// 派发前后的本地探针补充或覆盖位置标志。
    ///
    /// 处理器写入只按真实传播到已挂载绑定的值失效（直接消费者，或 memo 链
    /// 每一跳重算出不同值并命中绑定）与本 runtime 观察到的 Store 非空提交
    /// 记账；memo 链的后续跳在收尾 flush 里结算，证据窗口覆盖到 flush 之后。
    /// 观察者由 `For` 行集的 attach 与 `Field` 句柄安装：从未被本 runtime
    /// 观察的 Store 的提交不进入证据。撤销/重做的 handler 返回 `Err` 或
    /// panic 时，失败前写下的绑定值若随收尾提交仍置位，即使本地派发已经
    /// 恢复。
    ///
    /// 文本编辑的 handler panic 会放弃尚未结算的本地编辑：受控输入由 `value`
    /// 绑定还原，帧不变则不置位；没有 `value` 绑定的输入在收尾提交时保留并
    /// 发布已输入的文本，按已提交帧差异置位。收尾在刷新之前失败（未提交）
    /// 时，两类输入都恢复到 turn 前帧。`input()` 的外部替换在 panic 时不会被撤销，
    /// 绑定丢弃或对齐回已提交帧的替换/编辑按已提交影子判定，帧相同则保持
    /// 静默。`value={once(...)}` 同样是文本值绑定：panic 回滚恢复 turn 前帧，
    /// 随后的收尾把编辑器对齐到字面值，已输入但未提交的文本因此被替换。
    ///
    /// 这是“提交了一个不同帧”的信号，不是逐像素的呈现 diff：处理器写入后
    /// 又提交一帧等值呈现仍算变化。需要精确内容比较的宿主要读取已提交的
    /// 快照。普通 turn（复选 `change`、文本编辑与 `input()`、撤销/重做、
    /// 组合、click/press/submit、直接与路由 keydown、文件拖放与窗口/应用
    /// 命令）都按整棵树的已提交呈现比较：值阶段在这些收尾里发布的文本帧
    /// 模型写入（被处理元素之外也算）、被处理输入的 caret 默认、已提交的
    /// 复选/文本帧变化、纯文本节点文本与属性/样式值的变化与提交的挂载
    /// 结构都会置位，即使焦点在别的节点上。拖放与命令没有单一目标树，
    /// 比较与显露标志覆盖所有树。比较覆盖仍挂载的文本输入帧、复选值、
    /// 焦点、挂载结构，以及
    /// 快照在它们之外渲染的已提交内容（文本节点文本、属性值与样式值，含
    /// 文本输入的 `value` 与复选框的 `checked` 本地覆盖）；快照不渲染的
    /// 状态不参与。焦点/失焦/遍历命令不采样写入证据，只按已提交呈现差异
    /// 报告；随它们的收尾一并发布的 handler 写入同样按快照可见的内容变化
    /// 置位。
    /// 直接 caret/selection 原语（`set_caret_node`/
    /// `set_selection_node`/`select_all_node`）同样按提交判定：编辑位置真的
    /// 变化并推进了树 revision 时置位——已提交的文本帧包含未聚焦输入的
    /// caret/anchor/selection，因此不持焦点的输入也按同一提交规则报告；
    /// 等位重复写入、夹取到当前位置与空输入的 select_all 不提交也不置位。
    /// 这些直接原语的 `reveal` 仍只来自焦点元素的本地探针；拖放与命令的
    /// `reveal` 与普通 turn 一样来自已提交影子。
    pub const fn changed(&self) -> bool {
        self.changed
    }

    pub(super) fn set_reveal(&mut self, reveal: RevealFlags) {
        self.reveal = reveal;
    }

    /// 并入已提交影子给出的显露标志；与报告里已有的标志取并集。
    pub(super) fn merge_reveal(&mut self, reveal: RevealFlags) {
        self.reveal.merge(reveal);
    }

    pub(super) fn push_error(&mut self, error: TurnError) {
        self.errors.push(error);
    }

    pub(super) fn set_outcome(&mut self, consumed: bool, prevent_default: bool) {
        self.outcome = TurnOutcome {
            consumed,
            prevent_default,
        };
    }

    /// 合并内层默认动作（submit/checkbox）已经写入的 flow。
    pub(super) fn extend_outcome(&mut self, consumed: bool, prevent_default: bool) {
        self.outcome.consumed |= consumed;
        self.outcome.prevent_default |= prevent_default;
    }

    pub(super) fn mark_changed(&mut self) {
        self.changed = true;
    }

    /// 合并另一条 turn 报告（例如将成对 `keydown` + `keyup` 的变化、错误与显露结果合为一次交互报告）。
    pub fn merge(&mut self, other: Self) {
        self.absorb(other);
    }

    /// 合并一个嵌套默认动作的报告：错误、flow、显露标志与 changed 都要回到外层 turn。
    pub(super) fn absorb(&mut self, other: Self) {
        self.errors.extend(other.errors);
        self.changed |= other.changed;
        self.reveal.merge(other.reveal);
        self.outcome.consumed |= other.outcome.consumed;
        self.outcome.prevent_default |= other.outcome.prevent_default;
    }

    /// 取走错误列表；Delivery 批次把嵌套 Intent turn 的 typed 错误转换成
    /// 批次通道的 [`MountError`]。
    pub(crate) fn into_errors(self) -> Vec<TurnError> {
        self.errors
    }
}

impl FinishOutcome {
    /// 把收尾错误并入报告，返回是否提交了新 revision。
    pub(super) fn into_committed(self, report: &mut TurnReport) -> bool {
        if let Some(error) = self.error {
            report.push_error(turn_error_from_mount(error));
        }
        self.committed
    }
}

impl RefreshReport {
    /// 是否有任何有效呈现变化。
    pub const fn changed(&self) -> bool {
        self.changed
    }

    /// revision 推进的窗口键。
    pub fn changed_windows(&self) -> &[&'static str] {
        &self.changed_windows
    }

    /// 本次刷新遇到的 typed 读取失败，按值去重。
    ///
    /// 去重是 flush 级契约：`ReadFault` 不携带树身份，两个窗口读到相同
    /// fault 时只报告一份。
    pub fn faults(&self) -> &[ReadFault] {
        &self.faults
    }

    /// 本次刷新失败的树，按树顺序；每一棵都在这里，不只第一棵。
    ///
    /// 失败树里被拒绝的拟议结构不发布、保持其已提交状态；同一棵树中先
    /// 完成的结构提交与值绑定仍然有效，其它树照常刷新。绑定读取失败单独
    /// 由 [`RefreshReport::faults`] 报告。
    pub fn errors(&self) -> &[MountError] {
        &self.errors
    }

    /// 本次刷新是否没有失败树。
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    /// 自上次刷新报告或显式排空以来累积的开发诊断。
    pub fn diagnostics(&self) -> &[RuntimeDiagnostic] {
        &self.diagnostics
    }
}
