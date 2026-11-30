//! runtime `turn` 子模块。
//!
//! turn 循环：刷新与焦点结算、事件阶段、Intent/文本编辑入口、收尾与预算。

use super::observe::*;
use super::state::*;
use super::*;

impl Intent {
    pub const fn new(
        source: EventSource,
        target: EventTarget,
        payload: IntentPayload,
        modifiers: Modifiers,
    ) -> Self {
        Self {
            source,
            target,
            payload,
            modifiers,
        }
    }

    /// 指针点击一个元素；路由时使用 closest-wins。
    pub const fn click(target: NodeId) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Click {
                position: None,
                button: None,
                click_count: 1,
            },
            Modifiers::new(false, false, false, false),
        )
    }

    /// 激活一个窗口；携带的 activation 在派发前校验。
    pub const fn activate_window(window: WindowCtx) -> Self {
        Self::new(
            EventSource::Window,
            EventTarget::Window(WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            )),
            IntentPayload::Activate,
            Modifiers::new(false, false, false, false),
        )
    }

    pub const fn activate_app() -> Self {
        Self::new(
            EventSource::Window,
            EventTarget::App,
            IntentPayload::Activate,
            Modifiers::new(false, false, false, false),
        )
    }

    /// 带指针细节的点击；宿主在松开时构造，UIA 与测试使用默认细节。
    pub const fn click_detailed(
        target: NodeId,
        position: Option<crate::view::Point>,
        button: Option<crate::view::MouseButton>,
        click_count: u8,
        modifiers: Modifiers,
    ) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Click {
                position,
                button,
                click_count,
            },
            modifiers,
        )
    }

    /// 指针按下；`caret` 是宿主从场景算出的字符偏移，runtime 不依赖 render。
    pub const fn press(target: NodeId, caret: Option<usize>) -> Self {
        Self::new(
            EventSource::Pointer,
            EventTarget::Node(target),
            IntentPayload::Press { caret },
            Modifiers::new(false, false, false, false),
        )
    }

    /// 一个节点 keydown；target 通常是焦点节点。
    pub const fn keydown(target: NodeId, key: Key, modifiers: Modifiers) -> Self {
        Self::keydown_with(target, key, Code::Other(0), modifiers, false)
    }

    /// 带物理键、修饰键与 repeat 状态的节点 keydown。
    pub const fn keydown_with(
        target: NodeId,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Node(target),
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
            },
            modifiers,
        )
    }

    /// 没有节点焦点时的窗口根 keydown。
    pub const fn keydown_window(window: WindowCtx, key: Key, modifiers: Modifiers) -> Self {
        Self::keydown_window_with(window, key, Code::Other(0), modifiers, false)
    }

    /// 带物理键、修饰键与 repeat 状态的窗口根 keydown。
    pub const fn keydown_window_with(
        window: WindowCtx,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Self {
        Self::new(
            EventSource::Keyboard,
            EventTarget::Window(WindowTarget::new(
                window.runtime_id(),
                window.activation_id(),
            )),
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
            },
            modifiers,
        )
    }

    pub const fn source(self) -> EventSource {
        self.source
    }

    pub const fn target(self) -> EventTarget {
        self.target
    }

    pub const fn payload(self) -> IntentPayload {
        self.payload
    }

    pub const fn modifiers(self) -> Modifiers {
        self.modifiers
    }
}

impl TurnOutcome {
    pub const fn consumed(self) -> bool {
        self.consumed
    }

    pub const fn prevent_default(self) -> bool {
        self.prevent_default
    }
}

impl TurnBudget {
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
        }
    }
}

impl std::error::Error for TurnError {}

impl TurnReport {
    pub const fn outcome(&self) -> TurnOutcome {
        self.outcome
    }

    pub fn errors(&self) -> &[TurnError] {
        &self.errors
    }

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

impl State {
    /// 追加一条文本编辑谱系事件；超出测试序列所需的长度后丢弃最旧记录。
    pub(super) fn push_text_trace(&mut self, event: TextTrace) {
        self.text_trace.push_back(event);
        while self.text_trace.len() > TEXT_TRACE_EVENTS {
            self.text_trace.pop_front();
        }
    }

    /// 把编辑器文本推进到派发值并记录这次本地编辑。
    ///
    /// 派发快照在这里取：先落实本 turn 尚未应用的处理器写尝试，再读
    /// `value` 绑定的写入代数。Signal 在处理器内同步推进写入代数；通用行
    /// 的提交原本要等 flush 的 step 0，`on:keydown` 处理器先更新同一行时，
    /// 尝试会落在快照之后，Backspace/Delete 默认编辑会被误判为“处理器
    /// 写过”而结算回已提交值。
    pub(super) fn dispatch_text_edit(&mut self, element: usize, value: &str) {
        self.apply_dispatch_attempts();
        let epoch = self.element_value_epoch(element);
        let turn = self.current_turn_epoch();
        let trace = {
            let LocalState::TextInput(editor) = self.element_local_mut(element) else {
                unreachable!("dispatch requires a mounted text input");
            };
            editor.dispatch(value, epoch, turn)
        };
        self.push_text_trace(trace);
        self.mark_element_changed(element);
        self.mark_element_value_dirty(element);
    }

    /// 在文本编辑派发之前落实本 turn 的处理器写尝试。
    ///
    /// Signal 的写入代数在处理器内同步推进，派发快照因此天然包含处理器
    /// 已经完成的写入；通用行 Store 的提交先进入 [`PendingChanges`]，原本
    /// 只在 flush 的 step 0 推进尝试代数。派发前按 step 0 的相同规则落实
    /// 同一 turn、非 flush 产生的尝试，快照因此包含编辑之前完成的写入；
    /// `on:input` 等派发之后的写入仍由 step 0 推进，继续结算这次编辑。
    ///
    /// 每份 `Commit::updated` 等值尝试只落实一次：切片立即清空，同一 turn
    /// 后续的派发、同一次 flush 的 step 0 与失败 flush 的重试都不会再应用
    /// 它。一个 turn 至多派发一次文本编辑：处理器内再次派发的编辑进入 FIFO
    /// 队列，由 `drain_queued_intents` 在开始的新 turn 中派发，因此“派发
    /// 之前落实”对每个 turn 只有一次。`!in_flush` 是防御：flush 内产生的
    /// 写入不是处理器对文本编辑的响应，但现有公开入口不会在 flush 内再次
    /// 派发编辑，测试无法单独固定。
    pub(super) fn apply_dispatch_attempts(&mut self) {
        let pending = Rc::clone(&self.pending);
        let mut pending = pending.borrow_mut();
        let current_turn = pending.turn;
        let todo_store = self.todo_store.id();
        for (store, _changes, updated, entry_turn, in_flush) in pending.entries_mut() {
            if store == todo_store {
                // Todo 的别名尝试在 `finish_transaction` 中同步记录。
                updated.clear();
                continue;
            }
            if entry_turn == current_turn && !in_flush {
                self.note_row_write_attempts(store, updated);
            }
            updated.clear();
        }
    }

    /// 文本输入的 L4 caret/selection 默认；返回是否改变本地编辑状态。
    pub(super) fn move_text_caret(&mut self, element: usize, key: Key, shift: bool) -> bool {
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        let length = editor.value.chars().count();
        let caret = editor.caret.min(length);
        let anchor = editor.anchor.min(length);
        let selection = editor
            .selection
            .filter(|(start, end)| start != end)
            .map(|(start, end)| (start.min(length), end.min(length)));
        let (caret, anchor, selection) = match key {
            Key::ArrowLeft => match (shift, selection) {
                (false, Some((start, _))) => (start, start, None),
                _ => {
                    let next = caret.saturating_sub(1);
                    if shift {
                        (next, anchor, Some((anchor.min(next), anchor.max(next))))
                    } else {
                        (next, next, None)
                    }
                }
            },
            Key::ArrowRight => match (shift, selection) {
                (false, Some((_, end))) => (end, end, None),
                _ => {
                    let next = (caret + 1).min(length);
                    if shift {
                        (next, anchor, Some((anchor.min(next), anchor.max(next))))
                    } else {
                        (next, next, None)
                    }
                }
            },
            Key::Home => {
                if shift {
                    (0, anchor, Some((0, anchor)))
                } else {
                    (0, 0, None)
                }
            }
            Key::End => {
                if shift {
                    (length, anchor, Some((anchor.min(length), length)))
                } else {
                    (length, length, None)
                }
            }
            _ => return false,
        };
        let changed =
            editor.caret != caret || editor.anchor != anchor || editor.selection != selection;
        editor.caret = caret;
        editor.anchor = anchor;
        editor.selection = selection;
        changed
    }

    /// 取走 Delivery 批次收尾仍未消费的 flush 错误。
    ///
    /// 多树 flush 的第一棵经返回值传播，其余在 `turn.extra_flush_errors`；
    /// 批次报告在结束 turn 归属前把它们全部收走，不能静默清空。批次末
    /// 处理器错误、预算超限、`FieldFault`/`CleanupPanicked` 与尚未消费的
    /// 其余失败由 [`State::finish_delivery_turn`] 一并收走；批次内排队的
    /// Intent 由 [`Runtime::drive_tasks`] 在同一批次内 drain。
    pub(crate) fn take_turn_extras(&mut self) -> Vec<MountError> {
        let mut extras = std::mem::take(&mut self.turn.extra_flush_errors);
        if let Some(error) = self.take_structure_write() {
            extras.push(error);
        }
        extras
    }

    /// 结束一个没有收尾报告的直接原语 turn（提前返回、`set_row_windows`
    /// 失败批次）。
    ///
    /// 这些路径没有 [`TurnReport`] 可写；本 turn 暂存的 handler 错误与排队
    /// Intent 属于这个被放弃的 turn，不能让它们在同一次公开刷新里复活，也
    /// 不能留给下一次无关 turn 执行。更早 turn 的记录不受影响：被中断的
    /// Delivery 批次留下的 Intent，以及非 turn 刷新暂存、等待下一次普通
    /// turn 的 handler 错误都必须保留。cleanup panic 仍保留在开发诊断里。
    /// Delivery 批次不能用这个入口：它有自己的 `DeliveryReport` 通道，
    /// 由 [`State::finish_delivery_turn`] 收走可报告的错误，并由
    /// [`Runtime::drain_delivery_intents`] 在同批次内 drain 排队 Intent。
    pub(crate) fn end_turn_scope(&mut self) {
        let abandoned = self.turn.active.then_some(self.turn.epoch);
        self.turn.active = false;
        if let Some(epoch) = abandoned {
            self.turn
                .pending_errors
                .retain(|error| error.epoch != epoch);
            self.turn
                .queued_intents
                .retain(|queued| queued.epoch != epoch);
        }
        self.turn.field_faults.clear();
        self.turn.cleanup_panics.clear();
        self.turn.extra_flush_errors.clear();
        self.turn.budget_exceeded = false;
        self.turn.flush_failed = false;
        // 没有被任一 staging 检查或批次报告消费的标记不能留给下一个 turn。
        self.structure_write = None;
        self.structure_write_scopes.clear();
    }

    /// 结束一个 Delivery 批次，返回可并入 `DeliveryReport` 的错误。
    ///
    /// 批次末 flush 会运行焦点/blur 处理器，并可能记录创建拒绝、并发
    /// Context/Write 错误、绑定 fault 与 cleanup panic；它们的 `Err`/panic
    /// 与预算超限没有独立 [`TurnReport`] 可写，但批次报告是这些错误的
    /// 通道，不能像直接原语的提前返回那样静默清空。只收走本批次 epoch 的
    /// pending 记录（flush 暂存项在记录时带上当前 epoch）：非 turn 刷新
    /// 暂存的错误等待下一次普通 turn，不能冒充批次错误。turn 级集合
    /// （field fault、cleanup panic、多树其余失败与结构写入标记）属于本
    /// 批次，一并转成批次通道的错误。
    pub(crate) fn finish_delivery_turn(&mut self) -> Vec<MountError> {
        let epoch = self.turn.epoch;
        let mut errors = Vec::new();
        let mut retained = Vec::new();
        for error in self.turn.pending_errors.drain(..) {
            if error.epoch == epoch {
                errors.push(error.into_mount_error());
            } else {
                retained.push(error);
            }
        }
        self.turn.pending_errors = retained;
        if std::mem::take(&mut self.turn.budget_exceeded) {
            errors.push(MountError::BudgetExceeded);
        }
        errors.extend(
            std::mem::take(&mut self.turn.field_faults)
                .into_iter()
                .map(MountError::Read),
        );
        errors.extend(
            std::mem::take(&mut self.turn.cleanup_panics)
                .into_iter()
                .map(MountError::CleanupPanicked),
        );
        // `drive_tasks` 通常在批次 flush 后已经用 `take_turn_extras` 取走
        // 多树其余失败与结构写入标记；这里收走尚未消费的项，避免静默清空。
        errors.append(&mut std::mem::take(&mut self.turn.extra_flush_errors));
        if let Some(error) = self.take_structure_write() {
            errors.push(error);
        }
        self.turn.active = false;
        self.structure_write_scopes.clear();
        errors
    }

    /// 记录一个被捕获的 cleanup 或释放批次析构 panic；同一消息在同一窗口
    /// 下只上报一次。
    ///
    /// 清理链在 turn 结算内运行时，panic 同时归入该 turn 的
    /// [`TurnError::CleanupPanicked`]；`RefreshReport` 的开发诊断保留不变。
    pub(crate) fn record_cleanup_panic(&mut self, panic: PanicInfo) {
        let diagnostic = RuntimeDiagnostic::CleanupPanicked(panic.clone());
        self.push_diagnostic(diagnostic);
        if self.turn.active && !self.turn.cleanup_panics.contains(&panic) {
            self.turn.cleanup_panics.push(panic);
        }
    }

    /// 从 Idle 状态开始一个新 turn 的预算计数；暂存错误保留给收尾报告。
    ///
    /// 每个 turn 取新的单调 epoch；处理器错误与排队 Intent 据此只归属于
    /// 记录它们的 turn，收尾不会误领更早的记录。同时推进提交日志的 turn
    /// 序号：上一次 turn 没有走到 step 0 就结束时，它留下的写尝试不能在
    /// 本次 turn 的 flush 里推进编辑器代数。
    pub(crate) fn begin_turn(&mut self) {
        self.turn.active = true;
        self.turn.epoch = self.next_turn_epoch;
        self.next_turn_epoch = self.next_turn_epoch.saturating_add(1);
        self.turn.handlers = 0;
        self.turn.window_requests = 0;
        self.turn.structure_rounds = 0;
        self.turn.budget_exceeded = false;
        // 上一次 turn 若在收尾前失败，这些批次内的错误已随它的报告结束；
        // 不能把它们算到下一个无关 turn。
        self.turn.field_faults.clear();
        self.turn.cleanup_panics.clear();
        self.turn.extra_flush_errors.clear();
        // 未被消费的 staging 写入标记同上：它属于上一个 turn 的 flush，
        // 不能让下一次无关 turn 在开头把旧标记当成新错误。作用域栈正常
        // 情况下已经为空；防御性清空只针对 unwind 穿过带借用析构的路径。
        self.structure_write = None;
        self.structure_write_scopes.clear();
        // 上一个 turn 未被消费的创建拒绝不带入新 turn。
        self.creation_error = None;
        // 已释放 Store 的读取器不参与新 turn 的读取与计费。
        self.prune_store_readers();
        // 上一次 turn 的 drain 若因内部 panic 中断，下一 turn 仍必须能继续。
        self.turn.draining_intents = false;
        // 独立的公开 turn 从干净的刷新记录开始；同一入口内的嵌套 turn 由
        // drain 在 `begin_turn` 之后恢复这个标记。
        self.turn.flush_failed = false;
        self.pending.borrow_mut().begin_turn();
    }

    /// 记录处理器错误或排队 Intent 时使用的 turn 归属；不在 turn 内为 0。
    pub(super) fn current_turn_epoch(&self) -> u64 {
        if self.turn.active { self.turn.epoch } else { 0 }
    }

    pub(super) fn set_text_input_caret(&mut self, target: &FindTarget, offset: usize) -> bool {
        let Some(element) = self.find_element(target) else {
            return false;
        };
        if !self.element_accepts_input(element) {
            return false;
        }
        let LocalState::TextInput(editor) = self.element_local_mut(element) else {
            return false;
        };
        if editor.is_composing() {
            return false;
        }
        let changed = editor.caret != offset
            || editor.anchor != offset
            || editor.selection != Some((offset, offset));
        editor.caret = offset;
        editor.anchor = offset;
        editor.selection = Some((offset, offset));
        if changed {
            self.mark_element_changed(element);
            if let Some(key) = self.tree_for_element(element) {
                self.commit_tree_revision(key);
            }
        }
        true
    }

    /// 旧焦点不在新的可聚焦集合时，下一次结算才产生接任目标。
    ///
    /// 只在旧一代的挂载顺序里选：同 tag 的下一控件、同 tag 的上一控件，
    /// 再退到任意下一控件、任意上一控件；本帧新挂载的控件不会因返场抢焦点，
    /// 当时禁用、本帧重新启用的旧控件仍然可以接任。
    pub(super) fn focus_settlement(&mut self, key: TreeSlot) -> Option<FocusSettlement> {
        let (old, old_id) = self.focused_record(key)?;
        let after = self.focus_order(key);
        // 同一个身份仍在新的可聚焦集合里才是有效焦点；槽位复用不算。
        if after.contains(&old) && self.element_is_current(old, old_id) {
            return None;
        }
        let (before, tag) = {
            let tree = self.tree_mut(key)?;
            (
                tree.settle_before.take().unwrap_or_default(),
                tree.focused_tag,
            )
        };
        let target = focus_replacement(self, &before, &after, old, old_id, tag);
        Some(FocusSettlement {
            old,
            // 只有仍在同一槽位上的原身份才接收 blur；复用槽位不是旧控件。
            blur_old: self.element_is_current(old, old_id),
            target,
        })
    }

    pub(super) fn take_element_event(
        &mut self,
        element: usize,
        kind: EventKind,
    ) -> Option<(usize, Event)> {
        let event = self.element_events(element).iter().copied().find(|id| {
            self.events
                .get(*id)
                .and_then(Option::as_ref)
                .is_some_and(|event| event_kind(event) == kind)
        })?;
        Some((event, self.events.get_mut(event)?.take()?))
    }
}

impl State {
    /// 记录元素所属树当前的脏标记；元素没有树时为空基线。
    pub(super) fn tree_dirty_baseline(&self, element: usize) -> TreeDirtyBaseline {
        let tree = self.tree_for_element(element);
        TreeDirtyBaseline {
            tree,
            was_dirty: tree.is_some_and(|tree| self.dirty_trees.contains(&tree)),
        }
    }

    /// 按树槽位记录脏标记；焦点移动的基线在 set_focused_in 之前取。
    pub(super) fn tree_dirty_baseline_for(&self, tree: TreeSlot) -> TreeDirtyBaseline {
        TreeDirtyBaseline {
            tree: Some(tree),
            was_dirty: self.dirty_trees.contains(&tree),
        }
    }

    /// 把树级脏标记恢复到本地改动之前；调用方必须已经恢复了本地帧。
    pub(super) fn restore_tree_dirty(&mut self, baseline: TreeDirtyBaseline) {
        let Some(tree) = baseline.tree else {
            return;
        };
        if baseline.was_dirty {
            self.dirty_trees.insert(tree);
        } else {
            self.dirty_trees.remove(&tree);
        }
    }
}

/// 读取仍挂载输入的组合帧；目标已卸载或没有组合时返回 `None`。
pub(super) fn composition_baseline(
    state: &State,
    node: NodeId,
    element: usize,
) -> Option<CompositionBaseline> {
    if !state.element_is_current(element, node) {
        return None;
    }
    let LocalState::TextInput(editor) = state.element_local(element) else {
        return None;
    };
    Some(CompositionBaseline {
        value: editor.value.clone(),
        caret: editor.caret,
        anchor: editor.anchor,
        selection: editor.selection,
        composition: editor.composition.clone()?,
        // 基线在 commit_composition 派发任何编辑之前取：恢复时把
        // `dispatch_text_edit` 标脏的树一起还原。
        dirty: state.tree_dirty_baseline(element),
    })
}

/// 收尾没有提交时把未发布的组合终态恢复到 turn 前。
///
/// `commit_composition` 在派发处理器之前就取走了 preedit；刷新之前失败的
/// 收尾不会运行值阶段，保留移除后的本地帧会让下一次 turn 的基线（preedit
/// 与 caret）说谎。只作用于同一个仍挂载的输入。
pub(super) fn restore_composition_baseline(
    state: &mut State,
    node: NodeId,
    element: usize,
    baseline: &CompositionBaseline,
) {
    if !state.element_is_current(element, node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.restore_dispatch(&TextSnapshot {
            value: baseline.value.clone(),
            caret: baseline.caret,
            anchor: baseline.anchor,
            selection: baseline.selection,
        });
        editor.composition = Some(baseline.composition.clone());
    }
    state.restore_tree_dirty(baseline.dirty);
}

/// 收尾没有提交时，把未发布的本地编辑恢复到 turn 前的帧。
///
/// 失败的刷新没有运行值阶段，受控绑定也不会重新对齐；保留未结算的本地
/// 值会让下一次 turn 的基线（值、caret）说谎。只作用于同一个仍挂载的输入。
/// 本地帧恢复后树与 turn 前相同，`dirty` 一并回滚，下一次 `finish_turn`
/// 不会提交这棵等值的树。
pub(super) fn restore_text_frame(
    state: &mut State,
    node: NodeId,
    element: usize,
    snapshot: &TextSnapshot,
    dirty: TreeDirtyBaseline,
) {
    if !state.element_is_current(element, node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.restore_dispatch(snapshot);
    }
    state.restore_tree_dirty(dirty);
}

/// 收尾没有提交时把 caret 默认的本地移动恢复到默认之前。
///
/// 未发布的 caret 移动只存在于本地状态；留在那里会让下一次 turn 的
/// 基线说谎，回到已提交位置的往返会被当成一次新的呈现变化与显露。
/// 与文本/组合恢复一样先按 NodeId 校验槽位仍属于原元素，再把默认动作
/// 标脏的树恢复到默认之前。
pub(super) fn restore_caret_frame(state: &mut State, baseline: &CaretBaseline) {
    if !state.element_is_current(baseline.element, baseline.node) {
        return;
    }
    if let LocalState::TextInput(editor) = state.element_local_mut(baseline.element) {
        editor.caret = baseline.caret;
        editor.anchor = baseline.anchor;
        editor.selection = baseline.selection;
        editor.clamp_offsets();
    }
    state.restore_tree_dirty(baseline.dirty);
}

/// 文本输入是否有只读的 `value` 绑定。
///
/// panic 回滚时受控输入由绑定还原（本地临时文本随收尾丢弃），未绑定输入
/// 没有模型可回滚，已提交的输入文本必须保留。`value={once(...)}` 也在
/// 文本绑定表里，算这里的有值绑定：panic 回滚恢复 turn 前帧，随后的收尾
/// 把编辑器对齐到 `once` 的字面值，已输入但未提交的文本会被替换成字面值。
pub(super) fn text_input_has_value_binding(state: &State, element: usize) -> bool {
    let Some(table) = state.element_binding_table(element) else {
        return false;
    };
    state
        .element_attrs(element)
        .iter()
        .any(|attr| attr.name == "value" && table.is_text(attr.binding))
}

pub(super) fn event_kind(event: &Event) -> EventKind {
    match event {
        Event::Click(_) => EventKind::Click,
        Event::ClickCapture(_) => EventKind::ClickCapture,
        Event::ClickBubble(_) => EventKind::ClickBubble,
        Event::DblClick(_) => EventKind::DblClick,
        Event::Input(_) => EventKind::Input,
        Event::Change(_) => EventKind::Change,
        Event::Submit(_) => EventKind::Submit,
        Event::KeyDown(_) => EventKind::KeyDown,
        Event::KeyDownCapture(_) => EventKind::KeyDownCapture,
        Event::KeyDownBubble(_) => EventKind::KeyDownBubble,
        Event::Focus(_) => EventKind::Focus,
        Event::Blur(_) => EventKind::Blur,
        Event::CompositionStart(_) => EventKind::CompositionStart,
        Event::CompositionUpdate(_) => EventKind::CompositionUpdate,
        Event::CompositionEnd(_) => EventKind::CompositionEnd,
        Event::CompositionCancel(_) => EventKind::CompositionCancel,
    }
}

pub(super) fn event_kind_name(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Click => "click",
        EventKind::ClickCapture => "click_capture",
        EventKind::ClickBubble => "click_bubble",
        EventKind::DblClick => "dblclick",
        EventKind::Input => "input",
        EventKind::Change => "change",
        EventKind::Submit => "submit",
        EventKind::KeyDown => "keydown",
        EventKind::KeyDownCapture => "keydown_capture",
        EventKind::KeyDownBubble => "keydown_bubble",
        EventKind::Focus => "focus",
        EventKind::Blur => "blur",
        EventKind::CompositionStart => "compositionstart",
        EventKind::CompositionUpdate => "compositionupdate",
        EventKind::CompositionEnd => "compositionend",
        EventKind::CompositionCancel => "compositioncancel",
    }
}

impl PhaseGuard {
    pub(super) fn enter(phase: Phase) -> Self {
        let previous = with_state(|state| {
            let previous = state.phase;
            state.phase = phase;
            previous
        });
        Self { previous }
    }
}

impl Drop for PhaseGuard {
    fn drop(&mut self) {
        with_state(|state| state.phase = self.previous);
    }
}

impl TurnScopeGuard {
    /// 接管一个已经 [`State::begin_turn`] 的 turn。
    pub(super) fn adopt(state: Rc<RefCell<State>>) -> Self {
        Self { state }
    }
}

impl Drop for TurnScopeGuard {
    fn drop(&mut self) {
        // 正常收尾（`drain_turn_state`）已经把 `active` 置为 false；只有
        // 没走到收尾的出口会命中这里。若此刻状态仍被借用（异常路径），
        // 放弃清理好过在析构里再次 panic。
        let Ok(mut state) = self.state.try_borrow_mut() else {
            return;
        };
        if state.turn.active {
            state.end_turn_scope();
        }
    }
}

impl FocusFlushError {
    /// 不区分阶段，仅取原始错误；供没有 `TurnReport` 通道的生命周期路径使用。
    pub(super) fn into_mount_error(self) -> MountError {
        match self {
            Self::Stalled(error) | Self::Refreshed(error) => error,
        }
    }
}

/// 事件槽的 `take → catch → put`：handler panic 时槽位也必须回到运行时。
///
/// 事件槽是所有元素事件处理器的统一入口，handler 预算在这里计数；超限后
/// 不再运行用户代码，turn 收尾报告 `BudgetExceeded`。
pub(super) fn invoke_event(
    event_id: usize,
    mut event: Event,
    invoke: impl FnOnce(&mut Event) -> HandlerOutcome,
) -> Result<HandlerOutcome, PanicInfo> {
    if charge_handler_slot() {
        with_state(|state| state.put_event(event_id, event));
        return Ok(HandlerOutcome::Ok);
    }
    let outcome = catch_panic(|| invoke(&mut event));
    with_state(|state| state.put_event(event_id, event));
    outcome
}

/// 为一次事件槽调用计数；超过 `TurnBudget::DEFAULT.handlers` 时返回 true。
pub(super) fn charge_handler_slot() -> bool {
    with_state(|state| {
        if state.turn.handlers >= TurnBudget::DEFAULT.handlers {
            state.turn.budget_exceeded = true;
            return true;
        }
        state.turn.handlers += 1;
        false
    })
}

/// click 家族槽返回 `HandlerOutcome`；event 槽在 panic 后也必须放回。
pub(super) fn invoke_click_event(
    event_id: usize,
    event: Event,
    click: &mut ClickEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Click(handler)
        | Event::ClickCapture(handler)
        | Event::ClickBubble(handler)
        | Event::DblClick(handler) => handler(click),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_input_event(
    event_id: usize,
    event: Event,
    input: &mut InputEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Input(handler) => handler(input),
        _ => HandlerOutcome::Ok,
    })
}

pub(super) fn invoke_change_event(
    event_id: usize,
    event: Event,
    change: &mut ChangeEvent,
) -> Result<HandlerOutcome, PanicInfo> {
    invoke_event(event_id, event, |event| match event {
        Event::Change(handler) => handler(change),
        _ => HandlerOutcome::Ok,
    })
}

/// 拟议结构失败时的报告优先级。
///
/// 结构 staging 记下的写入拒绝优先于同一作用域里随后发现的 factory/挂载
/// 错误（方案 §16.2 的“拒绝优先”）：拒绝本身就是拟议结构失败的原因，不能
/// 因为 `mount_plan` 或预刷新后来的错误把它静默降级。用户 panic 仍按 panic
/// 报告，标记只被消费——把 panic 换成写入拒绝会掩盖开发期错误。
pub(super) fn structure_failure(
    error: MountError,
    structure_write: Option<MountError>,
) -> MountError {
    match error {
        MountError::Panic(_) | MountError::FactoryPanicked(_) => error,
        _ => structure_write.unwrap_or(error),
    }
}

pub(super) fn turn_error_from_mount(error: MountError) -> TurnError {
    match error {
        MountError::FactoryFailed(error) => TurnError::FactoryFailed(*error),
        MountError::FactoryPanicked(panic) | MountError::Panic(panic) => {
            TurnError::FactoryPanicked(panic)
        }
        MountError::StructureWriteRejected { .. } => TurnError::StructureWriteRejected,
        MountError::Context { operation, phase } => {
            TurnError::Reactive(ReactiveError::Context { operation, phase })
        }
        MountError::Write(error) => TurnError::Reactive(ReactiveError::Write(error)),
        MountError::Read(fault) => TurnError::FieldFault(fault),
        MountError::Field(error) => TurnError::FieldFault(ReadFault::FieldMissing(error)),
        MountError::Store(error) => TurnError::Reactive(ReactiveError::Store(error)),
        MountError::WrongStore { expected, found } => {
            TurnError::Reactive(ReactiveError::WrongStore { expected, found })
        }
        MountError::DuplicateKey => TurnError::Reactive(ReactiveError::DuplicateKey),
        // 创建拒绝保留 typed 原因；它在 flush 里与 Context/Write 同时出现时
        // 由 `take_flush_faults` 的主错误优先级决定谁经入口返回。
        MountError::Creation(error) => TurnError::Creation(error),
        // 批次报告的错误变体只用于 `DeliveryReport`；若它们出现在 turn
        // 通道，保留 handler/budget 的 typed 语义。
        MountError::HandlerFailed(error) => TurnError::HandlerFailed(error),
        MountError::HandlerPanicked(panic) => TurnError::HandlerPanicked(panic),
        MountError::BudgetExceeded => TurnError::BudgetExceeded(TurnBudget::DEFAULT),
        MountError::CleanupPanicked(panic) => TurnError::CleanupPanicked(panic),
        // 其余 typed 失败都来自拟议结构（Show/For 分支或行）的挂载；turn
        // 边界按文档的 factory 契约归为 FactoryFailed，并保留内层错误。
        // `MountError` 非穷尽，后续阶段新增的变体也走这条兜底。
        error => TurnError::FactoryFailed(error),
    }
}

/// 记录 handler 结果；返回是否停止本事件后续阶段与默认动作。
pub(super) fn record_handler_stop(
    outcome: Result<HandlerOutcome, PanicInfo>,
    report: &mut TurnReport,
) -> bool {
    match outcome {
        Ok(HandlerOutcome::Ok) => false,
        Ok(HandlerOutcome::Err(error)) => {
            report.push_error(TurnError::HandlerFailed(error));
            true
        }
        Err(panic) => {
            report.push_error(TurnError::HandlerPanicked(panic));
            true
        }
    }
}

/// 把一次 handler 结果记入 turn 报告；返回是否发生了 panic。
pub(super) fn record_handler_outcome(
    outcome: Result<HandlerOutcome, PanicInfo>,
    report: &mut TurnReport,
) -> bool {
    match outcome {
        Ok(HandlerOutcome::Ok) => false,
        Ok(HandlerOutcome::Err(error)) => {
            report.push_error(TurnError::HandlerFailed(error));
            false
        }
        Err(panic) => {
            report.push_error(TurnError::HandlerPanicked(panic));
            true
        }
    }
}

impl Runtime {
    /// 刷新全部已提交树，并返回自上次报告以来的有效呈现变化。
    ///
    /// 报告是累计的：命令内部的刷新不会丢弃变化，调用方可以在一个 turn
    /// 结束后读取它，看到本 turn 推进过 revision 的树。
    ///
    /// # 错误与优先级
    ///
    /// flush 的 typed 失败不变成入口错误：`Err` 只表示刷新前置条件不成立
    /// （没有已提交界面）；每一棵失败的树都进入 [`RefreshReport::errors`]，
    /// 同一棵树内同时记录的绑定 fault 仍由 [`RefreshReport::faults`] 交付。
    /// 活动 turn 内的多树失败仍进入该 turn 的 `TurnReport.errors`。
    ///
    /// 同一轮 flush 里结构写入拒绝、`Context` fault、`Write` 错误与隐式
    /// 创建拒绝可能同时出现；`State::take_flush_faults` 只把优先级最高的
    /// 一类作为本轮的入口错误（**StructureWriteRejected → Context → Write
    /// → Creation**），其余已经取走并以 typed 错误暂存到本轮记录，不会留在
    /// `fault`/`write_error` 里阻塞下一轮。缓冲的创建拒绝保持
    /// [`TurnError::Creation`]；多棵树同一轮失败时，第一棵树的错误是本轮
    /// 第二个错误，后续树的错误按树顺序追加。非 turn 的公开刷新把失败树
    /// 记入 `RefreshReport::errors`；非 turn 暂存的 flush 错误没有本次报告
    /// 通道，由下一次普通 turn 收尾取走，不能冒充另一批次的结果。
    pub fn refresh(&mut self) -> Result<RefreshReport, MountError> {
        if self.tree_keys().is_empty() {
            // 没有已提交界面时刷新不会运行 step 0/值阶段；委托清理丢弃
            // 已消费提交与删除行历史，返回的前置条件错误保持不变。
            self.settle_windowless_cleanup();
            return Err(MountError::Component("no committed interface is mounted"));
        }
        let result = self.refresh_internal();
        let mut report = self.take_refresh_report();
        if let Err(error) = result {
            // `refresh_internal` 把额外失败树记入 `refresh_errors`；第一棵
            // 仍经返回值传播。报告是刷新边界的唯一错误通道，两者在同一份
            // 报告里交付。
            report.errors.insert(0, error);
        }
        Ok(report)
    }

    pub(crate) fn refresh_internal(&mut self) -> Result<(), MountError> {
        // 同一个 settlement 内的刷新已经运行并失败：失败的 Show/For 仍带
        // dirty 标记，下一次独立 turn 会重试一次。这里不再重跑，避免剩余
        // 排队 Intent 的嵌套 turn 或同 turn 的后续收尾重复执行用户 factory、
        // 重复报告同一个错误。非 turn 刷新（`turn.active` 为假）不受影响。
        // 公开 `Runtime::refresh` 不安装线程上下文，这里直接借用 state。
        let settlement_failed = {
            let state = self.state.borrow();
            state.turn.active && state.turn.flush_failed
        };
        if settlement_failed {
            return Ok(());
        }
        let result = self.refresh_internal_once();
        // 已释放 Store 的读取器不参与后续 turn。成功与失败都回收：失败帧
        // 里的工厂/绑定可能登记了新的读取器，重试循环不能让
        // `store_reader_entries` 随每次失败增长。
        self.state.borrow_mut().prune_store_readers();
        if result.is_err() {
            let mut state = self.state.borrow_mut();
            if state.turn.active {
                state.turn.flush_failed = true;
            }
        }
        result
    }

    pub(super) fn refresh_internal_once(&mut self) -> Result<(), MountError> {
        if self.tree_keys().is_empty() {
            // 没有已提交界面时没有绑定需要读到删除帧；延迟清理不能只等
            // 值阶段之后的清扫——窗口关闭后的应用命令、任务批次与公开
            // 刷新入口永远走不到那里，行历史与等值提交会留到 runtime 结束。
            self.settle_windowless_cleanup();
            return Err(MountError::Component("no committed interface is mounted"));
        }
        // flush 内（memo、工厂、焦点结算）发起的 Store 写入记录 `in_flush`：
        // 它们不是某个文本编辑的处理器写入，等值尝试不能结算后来的编辑。
        let flush_pending = Rc::clone(&self.state.borrow().pending);
        let _flush_scope = FlushScope::enter(&flush_pending);
        let (consumed, stores) = {
            let mut state = self.state.borrow_mut();
            state.read_faults.clear();
            if !state.turn.active {
                // 非 turn 刷新每次重新收集；未被报告取走的旁路错误不能
                // 留给下一次无关刷新。
                state.refresh_errors.clear();
            }
            // 上一个 turn 的补丁已经交付；新 turn 从空日志开始。
            let _ = state.binding_patches.take();
            let mut stores: Vec<StoreId> = state.pending.borrow().stores().collect();
            stores.sort();
            stores.dedup();
            (state.pending.borrow().mark(), stores)
        };
        // 通用 Store 的投影 `For` 没有 Todo filter 的 `Rows` 槽；按 StoreId
        // 保守标脏：任一提交都可能改变成员、顺序或行数据。
        for store in stores {
            self.state
                .borrow_mut()
                .mark_consumers_dirty(DepKey::Projection(store));
        }
        // 通用行字段：精确字段变化按 (RowId, FieldId) 失效；删除行保守失效
        // 该 Store 的全部已注册字段。Todo Store 的提交在 finish_transaction
        // 里同步应用，这里跳过以免重复。
        let state_rc = self.state.clone();
        let todo_store = state_rc.borrow().todo_store.id();
        let pending = Rc::clone(&state_rc.borrow().pending);
        {
            let mut pending = pending.borrow_mut();
            let current_turn = pending.turn;
            let mut state = state_rc.borrow_mut();
            let runtime = state.id;
            for (store, changes, updated, entry_turn, in_flush) in pending.entries_mut() {
                // 提交日志在本帧值阶段完成后丢弃；结构错误的重试仍要
                // 隔离这些删除行与成员迁移 Store，否则 memo 会在卸载前重算。
                // Todo 提交也走这里：它的删除/成员迁移在 finish_transaction
                // 里同步标脏，但隔离集合必须与其它 Store 一样在丢弃日志前
                // 留下，失败重试才不会再求值已删除行的 memo。
                if !changes.removed.is_empty() {
                    state
                        .pending_quarantine_rows
                        .extend(changes.removed.iter().copied());
                }
                if !changes.membership.is_empty() {
                    state.pending_quarantine_stores.insert(store);
                }
                if store == todo_store {
                    // Todo 的别名尝试在 finish_transaction 中同步记录；
                    // 这里仍消费掉更新的行，失败重试才不会再应用一次。
                    updated.clear();
                    continue;
                }
                // 等值尝试只在“本 turn、非 flush 产生的处理器写入”语义下
                // 推进；真实值变化不受这条限制。
                let handler_attempts = entry_turn == current_turn && !in_flush;
                for (row, field) in &changes.fields {
                    let key = crate::node::FieldKey::new(runtime, store, Some(*row), *field, None);
                    state.bump(DepKey::Field(key));
                    if !handler_attempts {
                        // 真实值变化必须送达编辑器：过期提交或 flush 内提交
                        // 若只推进失效代数，编辑器不会重新观察，会保留过期
                        // 本地文本并在下一次编辑时覆盖已提交的真实写入。
                        // 字段级尝试只结算真正变了的字段。
                        state.note_field_write_attempt(key);
                    }
                }
                if let Some(fields) = state.store_field_ids(store) {
                    // 更新尝试覆盖相等写入：字段值没变时净变化为空，但
                    // 挂载的文本输入仍要把本地编辑结算到已提交值。等值尝试
                    // 只在记录它的 turn、且不在 flush 内产生时推进：在 turn
                    // 开始前记录、但该 turn 没走到 step 0（收尾在刷新前返回
                    // fault）的尝试在这里丢弃，否则会越过下一次编辑的派发
                    // 快照；flush 内由 memo/工厂发起、或同 turn 更早一次
                    // flush 遗留的等值尝试同样不能结算后续编辑。相等写入
                    // 没有值变化，丢弃安全。
                    //
                    // `updated` 切片只应用一次并立即清空：失败的 flush 保留
                    // 净变化供重试，但这个等值尝试切片不会重放，否则失败
                    // turn 之后的编辑会被过期尝试误判为“本 turn 处理器写过”。
                    // 上面的 `changes.fields`（过期或 flush 内真实变化）与
                    // 下面的删除行不在此列：日志因值阶段失败而保留时，重试
                    // 会再次推进它们的字段/行代数；真实值变化已经送达，
                    // 重试只把同一批绑定再次结算到已提交值。
                    //
                    // `!in_flush` 是防御：现有公开入口不会在 flush 内再次
                    // 派发文本编辑，测试无法单独固定这一半条件；保留它是
                    // 防止将来嵌套 flush 把 memo/工厂写入算作处理器写入。
                    if handler_attempts {
                        // 已由派发前的落实消费过的切片为空；这里只处理
                        // 尚未在编辑派发时应用的尝试（例如 `on:input` 在
                        // 派发之后才写模型，或本 turn 没有文本编辑）。
                        state.note_row_write_attempts(store, updated);
                    }
                    // 删除先把失效代数推到已挂载绑定：文本输入与普通绑定
                    // 本帧都要读到 `FieldMissing`；历史在值阶段之后丢弃。
                    // 这一步在派发之后执行，删除行也不在 `Commit::updated`
                    // 中，因此同一 turn 的删除（即使 `on:keydown` 在默认编辑
                    // 之前删除了该行）会推进尝试代数并结算这次编辑。
                    for row in &changes.removed {
                        for field in fields.iter() {
                            let key = crate::node::FieldKey::new(
                                runtime,
                                store,
                                Some(*row),
                                *field,
                                None,
                            );
                            state.bump(DepKey::Field(key));
                            state.note_field_key_write(key);
                        }
                    }
                }
                updated.clear();
                state.queue_row_purge(&changes.removed);
            }
        }
        self.settle_quarantined_memos();
        self.take_flush_faults()?;
        self.state.borrow_mut().value_stage_incomplete = false;
        let refresh = self.refresh_all_once();
        // 删除清理与已消费提交的丢弃在值阶段完成后立即结算，而不是等整次
        // 刷新成功：结构错误之后值阶段仍然完整执行，保留日志只会让下一次
        // 重试按 removed × fields 重放失效与尝试。值阶段中途失败时后面的
        // 绑定还没读到删除帧，必须保留待清理行与日志。
        if !self.state.borrow().value_stage_incomplete {
            // 值阶段已经读到删除行的失效代数；现在才丢弃写入历史，否则
            // 同帧求值会按回落的代数把删除误判为“没有变化”。
            self.state.borrow_mut().purge_queued_rows();
            // step 6：本次消费的提交已经送达值阶段；结构重试依靠 dirty
            // 标记，不依赖提交日志。flush 执行中（结构/工厂）产生的提交
            // 追加在 mark 之后，仍保留到下一次 flush 的 step 0。写尝试在
            // step 0 已按 turn/flush 归属应用（不适用的等值尝试直接丢弃，
            // 真实值变化总是送达）；只有 `updated` 等值切片不重放，
            // `changes.fields` 与删除行若因值阶段失败而保留，重试会再次
            // 推进它们的代数。
            self.state
                .borrow()
                .pending
                .borrow_mut()
                .drain_consumed(consumed);
        }
        if let Err(error) = refresh {
            // 结构提交失败时旧行保留；memo worklist 只在本轮开始时运行，
            // flush 在错误处结束，因此本帧后续不会再结算这些行的 memo。
            // 已完成的窗口保留本帧结果；不能让焦点身份停留在已被移除或禁用的旧目标上。
            self.clear_invalid_focus();
            return Err(error);
        }
        self.settle_focus()?;
        // 结构提交与 owner 释放期间记录的创建拒绝在 flush 末尾交付；它不影响
        // 已提交的写入与结构，但必须进入本 turn 的错误通道。
        let creation = self.state.borrow_mut().creation_error.take();
        // 结构已结算：隔离集合只服务未完成的结构重试，成功一帧即可释放。
        // 创建拒绝不影响这个判断：它不改动结构，后续刷新仍从干净隔离集合出发。
        self.state.borrow_mut().clear_quarantine();
        if let Some(error) = creation {
            self.clear_invalid_focus();
            return Err(MountError::Creation(error));
        }
        Ok(())
    }

    /// 没有已提交界面时的延迟清理：丢弃已消费的提交日志、结算删除行的
    /// 写入历史并释放隔离集合。
    ///
    /// 没有树就不会再运行 step 0 与值阶段，也没有绑定需要读到删除帧；
    /// 挂载时绑定从模型当前值初始化，不依赖这份日志。窗口关闭后的应用
    /// 命令、任务批次、窗口关闭本身与不开启新 turn 的公开刷新入口都经
    /// 这里，等值提交与删除行历史不会留到 runtime 结束。
    pub(crate) fn settle_windowless_cleanup(&mut self) {
        let pending = Rc::clone(&self.state.borrow().pending);
        {
            let mut pending = pending.borrow_mut();
            let mark = pending.mark();
            pending.drain_consumed(mark);
        }
        {
            let mut state = self.state.borrow_mut();
            state.purge_queued_rows();
            state.clear_quarantine();
        }
    }

    /// flush step 0 + 1：按累计提交计算 quarantine，再结算可达的脏 memo。
    pub(super) fn settle_quarantined_memos(&mut self) {
        let quarantined = self.state.borrow().quarantined_rows();
        self.settle_memos(&quarantined);
    }

    /// settle 在 Phase::Memo 中运行；非法写入要像刷新期写入一样冒泡为
    /// Context 错误，而不是被随后每棵树的 fault 重置吞掉。
    ///
    /// 同一个 memo 可能同时记录结构写入拒绝、上下文 fault、写入错误与隐式
    /// 创建拒绝。入口只能返回一个 [`MountError`]，主错误按
    /// **StructureWriteRejected → Context → Write → Creation** 的优先级
    /// 选择；其余错误已经取走，按同一优先级以 typed [`MountError`] 暂存到
    /// 本轮 turn/批次记录，不再留在 `fault`/`write_error` 里被后续 tree
    /// 刷新重置吞掉。公开 `refresh` 不经过 turn 收尾时，暂存项由下一次 turn
    /// 报告取走。
    ///
    /// 公开 API 的受门写入发生在结构 staging 作用域内，由 factory 检查点
    /// 消费或经 turn 收尾报告；turn 级 `structure_write` 没有稳定的公开
    /// 入口场景（值阶段的用户代码只有 memo compute，处于 `Phase::Memo`）。
    /// 第一优先级由 `flush_fault_tests` 直接种入 State 固定，其余三级由
    /// `tests/creation_guard.rs` 的 memo 场景覆盖。
    pub(super) fn take_flush_faults(&mut self) -> Result<(), MountError> {
        let (structure_write, fault, write_error, creation) = {
            let mut state = self.state.borrow_mut();
            (
                state.take_structure_write(),
                state.fault.take(),
                state.write_error.take(),
                state.creation_error.take(),
            )
        };
        let mut deferred = Vec::new();
        let main = if let Some(error) = structure_write {
            if let Some(fault) = fault {
                deferred.push(State::context_error(fault));
            }
            if let Some(error) = write_error {
                deferred.push(MountError::Write(error));
            }
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(error)
        } else if let Some(fault) = fault {
            if let Some(error) = write_error {
                deferred.push(MountError::Write(error));
            }
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(State::context_error(fault))
        } else if let Some(error) = write_error {
            if let Some(error) = creation {
                deferred.push(MountError::Creation(error));
            }
            Some(MountError::Write(error))
        } else {
            creation.map(MountError::Creation)
        };
        self.defer_flush_errors(deferred);
        match main {
            Some(error) => {
                self.clear_invalid_focus();
                Err(error)
            }
            None => Ok(()),
        }
    }

    /// 把同一轮 flush 中未作为入口错误返回的 typed 错误暂存到本轮记录。
    ///
    /// 错误已经取走，不能再留给后续刷新；活动 turn 的收尾把这些记录并入
    /// `TurnReport.errors`，Delivery 批次则并入 `DeliveryReport`（见
    /// [`State::finish_delivery_turn`]）。公开 `Runtime::refresh` 没有 turn
    /// 报告可写，epoch 0 的记录由下一次 turn 收尾取走；再次
    /// [`Runtime::refresh`] 不会重复报告同一项。
    pub(super) fn defer_flush_errors(&self, errors: impl IntoIterator<Item = MountError>) {
        // 公开 `Runtime::refresh` 不安装线程上下文；这里直接借用 state，
        // 与 take_flush_faults 的取走方式一致。
        let mut state = self.state.borrow_mut();
        for error in errors {
            state.record_pending_mount_error(error);
        }
    }

    /// 取走累计的树 revision 变化，组装公开报告。
    pub(super) fn take_refresh_report(&mut self) -> RefreshReport {
        let mut state = self.state.borrow_mut();
        let keys = std::mem::take(&mut state.changed_trees);
        let faults = std::mem::take(&mut state.read_faults);
        let errors = std::mem::take(&mut state.refresh_errors);
        // 刷新报告不区分窗口；同一队列可能包含窗口 turn 产生、尚未被显式
        // 排空的诊断，因此这里取走整条队列，而不只是本次刷新新增的条目。
        let diagnostics = std::mem::take(&mut state.diagnostics)
            .into_iter()
            .map(|entry| entry.diagnostic)
            .collect();
        let mut report = RefreshReport {
            faults,
            errors,
            diagnostics,
            ..RefreshReport::default()
        };
        for key in keys {
            if !state.trees.contains_key(&key) {
                continue;
            }
            match key {
                TreeSlot::Root => report.root_changed = true,
                TreeSlot::Window(key) => report.changed_windows.push(key),
            }
        }
        report.changed = report.root_changed || !report.changed_windows.is_empty();
        report
    }

    pub(super) fn tree_keys(&self) -> Vec<TreeSlot> {
        self.state.borrow().trees.keys().copied().collect()
    }

    /// flush step 1：只结算仍被已挂载消费者可达的脏 memo。
    ///
    /// 一个 memo 重算相等时不会传播，因此下游不会被拉进 worklist；只被事件
    /// 处理器读取的 memo 保持惰性，也不会有挂载期副作用。`quarantined` 行上的
    /// 绑定不作为 liveness 种子：只服务这些行的 memo 本轮跳过，边保留到结构
    /// 提交确认卸载。
    pub(super) fn settle_memos(&mut self, quarantined: &BTreeSet<RowId>) {
        let state = self.state.clone();
        context::install(&state, || {
            let live = with_state(|state| state.live_memo_set(quarantined));
            let mut settled = BTreeSet::new();
            while let Some(id) = with_state(|state| state.next_dirty_live_memo(&live)) {
                // 无环图里每个 memo 一拍最多结算一次：依赖都在读取时先结算，
                // 之后的源写入在本帧被禁止。再次被选中说明动态依赖成环。
                if !settled.insert(id) {
                    with_state(|state| state.record_read_fault(ReadFault::GraphCycle));
                    break;
                }
                let (compute, previous) = with_state(|state| state.begin_memo(id));
                match catch_panic(|| compute.call()) {
                    Ok(value) => {
                        with_state(|state| state.finish_memo(id, value, previous, compute));
                    }
                    Err(panic) => {
                        with_state(|state| state.abort_memo(id, panic, previous));
                    }
                }
            }
        });
    }

    pub(super) fn refresh_all_once(&mut self) -> Result<(), MountError> {
        // 每轮开始新的求值轮次；同一 binding 每轮最多求值一次。
        // 这里不在已安装的上下文里，直接借 state。
        self.state.borrow_mut().bump_refresh_round();
        // 一棵树的错误只影响它自己：后续树仍然刷新，错误在最后统一报告。
        // 第一棵树的错误经返回值传播；其余树的错误留给活动 turn 的收尾，
        // 保证一次多树 flush 的每个失败都出现在 TurnReport.errors。非 turn
        // 刷新没有 turn 报告可写，后续失败树交给 `RefreshReport::errors`。
        let mut errors = Vec::new();
        for key in self.tree_keys() {
            if let Err(error) = self.refresh_tree_once(key) {
                errors.push(error);
            }
        }
        let mut errors = errors.into_iter();
        let Some(first) = errors.next() else {
            return Ok(());
        };
        let rest: Vec<MountError> = errors.collect();
        if !rest.is_empty() {
            let mut state = self.state.borrow_mut();
            if state.turn.active {
                // 活动 turn 收尾时把其余失败树并入它的 TurnReport。
                state.turn.extra_flush_errors.extend(rest);
            } else {
                // 非 turn 刷新（`Runtime::refresh`、宿主结构入口）把其余
                // 失败树交给 `RefreshReport::errors`，不能只保留第一棵。
                state.refresh_errors.extend(rest);
            }
        }
        Err(first)
    }

    /// 刷新一棵树；返回本次是否推进了这棵树的 revision。
    pub(super) fn refresh_tree_once(&mut self, key: TreeSlot) -> Result<bool, MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let (taken, previous_phase, previous_tree) = with_state(|state| {
                state.fault = None;
                let previous_phase = state.phase;
                let previous_tree = state.building_tree;
                state.phase = Phase::Binding;
                state.building_tree = Some(key);
                let focused = state.tree(key).and_then(|tree| tree.focused);
                let focused_id = state.tree(key).and_then(|tree| tree.focused_id);
                // 窗口化 For 在刷新里据此判断聚焦行是否仍在挂载窗口内；
                // 槽位可能在同帧被兄弟子树复用，身份要一起捕获。
                state.refresh_focus = focused;
                state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                let settle_before = focused.is_some().then(|| {
                    state
                        .element_order(key)
                        .into_iter()
                        .filter_map(|slot| {
                            state.elements.get(slot).map(|element| (slot, element.id))
                        })
                        .collect()
                });
                if let Some(entry) = state.tree_mut(key) {
                    entry.settle_before = settle_before;
                }
                (state.take_tree(key), previous_phase, previous_tree)
            });
            let Some(tree) = taken else {
                with_state(|state| {
                    state.refresh_focus = None;
                    state.refresh_focus_id = None;
                    state.building_tree = previous_tree;
                });
                return Ok(false);
            };
            let mut guard = TreeRefreshGuard::new(key, tree, previous_phase, previous_tree);
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_nodes(guard.nodes())
            }));
            guard.restore();
            // 刷新中的 panic（例如毒化且没有最后值的 memo 被文本槽读取）
            // 不能穿过公开入口；树已经放回，旧结构仍可继续使用。
            let result = match result {
                Ok(result) => result,
                Err(panic) => {
                    // panic 可能发生在结构阶段（值阶段不会运行）或值阶段。
                    // 两种情况都不能在本次 flush 结算删除历史。
                    with_state(|state| state.value_stage_incomplete = true);
                    Err(MountError::Panic(panic))
                }
            };
            let (fault, creation, write_error) = with_state(|state| {
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                // 焦点行被滚动窗口卸载时直接清除焦点；它不能结算到相邻行，
                // 那会把 Tab 的语义变成一次隐式焦点跳转（ADR-0011）。按身份
                // 比较：复用同一槽位的兄弟子树不算原焦点。
                if let Some(dropped) = state.window_focus_dropped.take()
                    && let Some((slot, id)) = state
                        .tree(key)
                        .and_then(|tree| Some((tree.focused?, tree.focused_id?)))
                    && id == dropped
                    && !state.element_is_current(slot, id)
                {
                    state.set_focused_in(key, None);
                }
                state.phase = previous_phase;
                (
                    state.fault.take(),
                    state.creation_error.take(),
                    state.write_error.take(),
                )
            });
            // revision 在焦点清理之后提交，聚焦行被窗口卸载也算本树变化。
            let changed = with_state(|state| state.commit_tree_revision(key));
            if let Err(error) = result {
                // 失败树的次要与并发 typed 失败不再写回 `state.fault`/
                // `state.write_error`：下一棵树的刷新会在入口清空 fault，
                // 后一棵树也会把上一棵的 write 当成自己的主错误，失效的
                // 通道最终还会被无关的关闭请求误领。这里按本树记录，与
                // 成功路径相同的 Context → Write → Creation 顺序暂存到本轮
                // 报告（活动 turn 的 drain、Delivery 批次，或非 turn 刷新
                // 留给下一次普通 turn）；多树刷新里每棵失败树各一次、按
                // 树序进入报告，不会因为只保留 `first_error` 而消失。
                self.defer_flush_errors(
                    fault
                        .map(State::context_error)
                        .into_iter()
                        .chain(write_error.map(MountError::Write))
                        .chain(creation.map(MountError::Creation)),
                );
                return Err(error);
            }
            // 一棵树的 refresh 可能同时记录三类错误；保留全部，主错误返回，
            // 其余进入本轮 turn 报告。
            if let Some(fault) = fault {
                self.defer_flush_errors(
                    write_error
                        .map(MountError::Write)
                        .into_iter()
                        .chain(creation.map(MountError::Creation)),
                );
                return Err(State::context_error(fault));
            }
            if let Some(error) = write_error {
                self.defer_flush_errors(creation.map(MountError::Creation));
                return Err(MountError::Write(error));
            }
            if let Some(error) = creation {
                return Err(MountError::Creation(error));
            }
            Ok(changed)
        })
    }

    /// 只求值一棵树的值绑定，不重跑结构触发。
    ///
    /// 失败批量 turn 的修复刷新重挂了旧行；新行的绑定槽没有已提交值，
    /// 必须补一次值阶段，否则动态文本/属性会呈现为空，直到下一次完整
    /// 刷新。结构已经稳定，这里只走值阶段，并沿用与完整刷新相同的
    /// panic 边界与树保护。
    ///
    /// panic 分支是防御性的：值绑定求值把来源 panic 收敛为 `ReadFault`
    /// 并保留最后已提交值，公开 API 无法让修复刷新本身 panic；`expect`
    /// 只覆盖运行时内部不变量（例如已挂载节点缺少绑定表）。因此没有
    /// 可构造的测试，保留分支是为了不变量被破坏时仍消费并发记录的
    /// 创建/上下文/写入错误。
    pub(super) fn refresh_values_once(&mut self, key: TreeSlot) -> Result<(), MountError> {
        let state = self.state.clone();
        context::install(&state, || {
            let (taken, previous_phase, previous_tree) = with_state(|state| {
                let previous_phase = state.phase;
                let previous_tree = state.building_tree;
                state.phase = Phase::Binding;
                state.building_tree = Some(key);
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                (state.take_tree(key), previous_phase, previous_tree)
            });
            let Some(tree) = taken else {
                with_state(|state| {
                    state.phase = previous_phase;
                    state.building_tree = previous_tree;
                });
                return Ok(());
            };
            let mut guard = TreeRefreshGuard::new(key, tree, previous_phase, previous_tree);
            let result = catch_panic(std::panic::AssertUnwindSafe(|| {
                self.refresh_value_nodes(guard.nodes())
            }));
            guard.restore();
            let (creation, fault, write_error) = with_state(|state| {
                state.phase = previous_phase;
                state.refresh_focus = None;
                state.refresh_focus_id = None;
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Err(panic) = result {
                // panic 是这次值刷新的主错误，但树已经放回；并发记录的上下文/
                // 写入错误以本轮 epoch 暂存，随失败批次收尾的
                // `end_turn_scope` 一并丢弃——批次没有 `TurnReport` 通道，
                // 首错已经经 `WindowError::Mount` 返回。创建拒绝是应用契约
                // 违反，按 detached 记录（epoch 0）留给下一次普通 turn。
                // 调用方（失败批次的修复刷新）会忽略返回值。
                self.defer_flush_errors(
                    fault
                        .map(State::context_error)
                        .into_iter()
                        .chain(write_error.map(MountError::Write)),
                );
                self.detach_repair_creation(creation);
                return Err(MountError::Panic(panic));
            }
            if let Some(fault) = fault {
                self.defer_flush_errors(write_error.map(MountError::Write));
                self.detach_repair_creation(creation);
                return Err(State::context_error(fault));
            }
            if let Some(error) = write_error {
                self.detach_repair_creation(creation);
                return Err(MountError::Write(error));
            }
            if let Some(error) = creation {
                return Err(MountError::Creation(error));
            }
            Ok(())
        })
    }

    pub(super) fn clear_invalid_focus(&mut self) {
        let mut state = self.state.borrow_mut();
        for key in state.trees.keys().copied().collect::<Vec<_>>() {
            let Some((slot, id)) = state.focused_record(key) else {
                continue;
            };
            // 槽位被复用后 `focused_in` 已经不再指向原身份，也必须清除。
            if !state.element_is_current(slot, id) || !state.is_focusable(slot) {
                state.set_focused_in(key, None);
            }
        }
    }

    /// 结构变化后的焦点结算只做一次批量决定；handler 造成的进一步变化在下一轮结算。
    ///
    /// blur/focus 处理器可能提交 Store；每一轮在结构刷新之前重新执行
    /// step 0/1，让焦点结算产生的删除行先进入 quarantine 再求值 memo。
    pub(super) fn settle_focus(&mut self) -> Result<(), MountError> {
        const MAX_SETTLEMENTS: usize = 8;

        let state = self.state.clone();
        context::install(&state, || {
            for round in 1..=MAX_SETTLEMENTS {
                with_state(|state| state.turn.structure_rounds = round as u32);
                if !self.settle_round(true)? {
                    return Ok(());
                }
                self.settle_quarantined_memos();
                self.take_flush_faults()?;
                self.refresh_all_once()?;
            }
            // 第 8 轮恰好收敛时焦点仍然有效；只有确实还有待结算的目标才做兜底清理。
            if self.settle_round(false)? {
                with_state(|state| {
                    state.turn.structure_rounds = MAX_SETTLEMENTS as u32 + 1;
                    state.turn.budget_exceeded = true;
                });
                self.settle_quarantined_memos();
                self.take_flush_faults()?;
                self.refresh_all_once()?;
            }
            Ok(())
        })
    }

    /// 结算每个有焦点的窗口一轮；返回是否还有待结算的目标。
    pub(super) fn settle_round(&mut self, keep_target: bool) -> Result<bool, MountError> {
        let mut settled = false;
        for key in self.tree_keys() {
            if let Some(settlement) = with_state(|state| state.focus_settlement(key)) {
                settled = true;
                self.apply_focus_settlement(key, settlement, keep_target)?;
            }
        }
        Ok(settled)
    }

    /// 应用一次焦点结算；`keep_target` 为 false 时只清理旧目标（第 8 轮兜底）。
    pub(super) fn apply_focus_settlement(
        &mut self,
        key: TreeSlot,
        settlement: FocusSettlement,
        keep_target: bool,
    ) -> Result<(), MountError> {
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        let mut panicked = false;
        if settlement.blur_old {
            with_state(|state| state.set_focused_in(key, None));
            panicked = self.fire_blur(settlement.old, FocusCause::Settlement);
        }
        match (keep_target, settlement.target) {
            (true, Some(target)) => {
                with_state(|state| state.set_focused_in(key, Some(target)));
                if !panicked {
                    self.fire_focus(target, FocusCause::Settlement);
                }
            }
            _ => with_state(|state| state.set_focused_in(key, None)),
        }
        // 焦点/blur 处理器同样可能记录创建拒绝、Context fault 与写入错误。
        // 三类都必须在这里取走：留下 Creation 会让之后无关的刷新/关闭请求
        // 误领这次结算的拒绝。入口只返回一个错误，其余以 typed 记录暂存到
        // 产生本次结算的 turn/批次报告。
        let (creation, fault, write_error) = with_state(|state| {
            state.phase = Phase::Idle;
            (
                state.creation_error.take(),
                state.fault.take(),
                state.write_error.take(),
            )
        });
        if let Some(fault) = fault {
            self.defer_flush_errors(
                write_error
                    .map(MountError::Write)
                    .into_iter()
                    .chain(creation.map(MountError::Creation)),
            );
            return Err(State::context_error(fault));
        }
        if let Some(error) = write_error {
            self.defer_flush_errors(creation.map(MountError::Creation));
            return Err(MountError::Write(error));
        }
        if let Some(error) = creation {
            return Err(MountError::Creation(error));
        }
        Ok(())
    }

    /// 指针点击：解析到元素后走 closest-wins 路由，并返回 turn 报告。
    pub fn click_text(&mut self, text: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Text(text.to_owned()),
            "click target not found",
            "click target not found",
            Self::activate_node,
        )
    }

    /// 指针点击：解析到元素后走 closest-wins 路由，并返回 turn 报告。
    pub fn click_label(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "click target not found",
            "click target not found",
            Self::activate_node,
        )
    }

    /// 已解析目标的直接 click：只运行该元素自己的 click handler 与节点默认。
    ///
    /// 不回溯祖先、不执行 capture/bubble、不触发表单提交；需要完整路由时用
    /// [`Self::activate_node`] 或 `dispatch_intent`。
    pub fn click_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 直接原语只接受自身有 click 处理器或节点内建默认的元素；
            // 普通容器需要完整路由，回到 activate_node。
            let handled = with_state(|state| {
                state.has_click_handler(element) || state.element_tag(element) == "checkbox"
            });
            if !handled {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Click,
                });
            }
            let mut click = ClickEvent::new(
                EventSource::Accessibility,
                node,
                None,
                None,
                1,
                Modifiers::default(),
            );
            let _phase = self.enter_event_phase();
            // 与 route_click 相同：节点默认可能在自己的收尾里先提交处理器
            // 写入，外层 finish_turn 只剩零 revision 差。证据在收尾 flush
            // 之后才比较，memo 链的后续传播才会计入。
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let mut report = TurnReport::default();
            let stop = self
                .run_click_event(element, EventKind::Click, &mut click, &mut report)?
                .unwrap_or(false);
            // 直接原语只跳过路由，不改变默认动作的门：与路由激活一样，
            // consume/prevent_default 都阻止节点默认。
            let mut nested_finalized = false;
            if !stop && !click.is_consumed() && !click.prevents_default() && report.is_ok() {
                nested_finalized = self.apply_click_default(
                    element,
                    false,
                    EventSource::Accessibility,
                    &mut report,
                )?;
            }
            report.extend_outcome(click.is_consumed(), click.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                // 复选默认的 change turn 已经刷新并结算了本 turn；直接
                // click 只补一次幂等的 record drain，不再重跑刷新。
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 嵌套默认可能已经提交了整个 turn，使收尾只剩零 revision 差；
            // 处理器自己的可见写入仍随那次提交进入呈现。等值对齐与恢复的
            // 相同帧没有影子差异，保持沉默。reveal 同样只取已提交帧。
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 路由后的激活：capture → 最近普通 handler → bubble → 节点/表单默认。
    pub(super) fn activate_element(
        &mut self,
        element: usize,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        if with_state(|state| state.element_effectively_disabled(element)) {
            return Ok((TurnReport::default(), false));
        }
        let node = with_state(|state| state.elements[element].id);
        self.route_click(node, source, None, None, 1, Modifiers::default())
    }

    /// 完整 click 路由；`hit` 是原始命中节点，普通处理器按 closest-wins 选择。
    ///
    /// 返回的报告附带本 turn 是否已经收尾：嵌套的 change/submit 默认在
    /// 自己的 turn 里运行刷新，route_click 因而跳过第二次收尾（失败 factory
    /// 不会被重跑）；没有嵌套默认时由 route_click 自己收尾。
    pub(super) fn route_click(
        &mut self,
        hit: NodeId,
        source: EventSource,
        position: Option<crate::view::Point>,
        button: Option<crate::view::MouseButton>,
        click_count: u8,
        modifiers: Modifiers,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            // 本 turn 的 click 处理器可能写状态，但节点默认（受控复选框的
            // change）会在自己的收尾里先提交这次写入；外层 finish_turn 再看
            // 不到 revision 差。这里记录派发前的写入证据与整次路由的
            // revision 水位，收尾后把“真实处理器写入 + 本 turn 确实提交过”
            // 补进 changed。证据窗口覆盖到默认动作的收尾 flush 之后：
            // memo 链的后续跳只在 flush 里重算，提前取样会漏掉它们。
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let hit_element = with_state(|state| state.element_for_node(hit))?;
            if with_state(|state| state.element_effectively_disabled(hit_element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(hit_element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            let path = with_state(|state| state.element_path(hit_element));
            let normal = with_state(|state| state.closest_click_target(hit))?;
            let mut click = ClickEvent::new(source, hit, position, button, click_count, modifiers);
            let _phase = self.enter_event_phase();
            let mut report = TurnReport::default();
            let mut stopped = false;

            for element in &path {
                if self
                    .run_click_event(*element, EventKind::ClickCapture, &mut click, &mut report)?
                    .unwrap_or(false)
                {
                    stopped = true;
                    break;
                }
            }
            if !stopped
                && let Some(element) = normal
                && self
                    .run_click_event(element, EventKind::Click, &mut click, &mut report)?
                    .unwrap_or(false)
            {
                stopped = true;
            }
            if !stopped {
                for element in path.iter().rev().skip(1) {
                    if self
                        .run_click_event(*element, EventKind::ClickBubble, &mut click, &mut report)?
                        .unwrap_or(false)
                    {
                        stopped = true;
                        break;
                    }
                }
            }
            if !stopped && click_count >= 2 {
                let target = with_state(|state| state.closest_dblclick_target(hit_element));
                if let Some(element) = target
                    && self
                        .run_click_event(element, EventKind::DblClick, &mut click, &mut report)?
                        .unwrap_or(false)
                {
                    stopped = true;
                }
            }
            let mut nested_finalized = false;
            if !stopped
                && !click.is_consumed()
                && !click.prevents_default()
                && report.is_ok()
                && !self.turn_budget_exceeded()
                && let Some(element) = normal
            {
                nested_finalized = self.apply_click_default(element, true, source, &mut report)?;
            }
            report.extend_outcome(click.is_consumed(), click.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if nested_finalized {
                // 嵌套 change/submit 已经运行了本 turn 的刷新并结算了 turn
                // 状态与排队 Intent；外层只补一次 record drain（幂等），不再
                // 重跑刷新。
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
            } else {
                self.finish_turn_committed(&mut report);
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 嵌套默认（change/activate）可能已经提交了整个 turn，使这里
            // 的收尾看不到 revision 差；处理器自己的可见写入仍随那次提交
            // 进入呈现，按本 turn 的 revision 水位补报。同一收尾发布的保留
            // 帧按已提交影子差异置位；等值对齐与恢复的相同帧保持沉默。
            // reveal 同样只取已提交帧。
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 运行一个 click 家族槽；返回该阶段是否有处理器以及是否停止传播。
    pub(super) fn run_click_event(
        &mut self,
        element: usize,
        kind: EventKind,
        click: &mut ClickEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        click.set_current_target(node);
        let outcome = invoke_click_event(event_id, event, click);
        let stop = record_handler_stop(outcome, report)
            || click.is_consumed()
            || self.turn_budget_exceeded();
        Ok(Some(stop))
    }

    /// 内建 click 默认：复选框切换；`allow_submit` 为 false 时不触发表单提交。
    ///
    /// 返回值表示嵌套的 change/submit 是否已经结束本 turn 的收尾（刷新是否
    /// 已经运行）；外层 route_click/keydown 据此跳过自己的收尾，避免失败
    /// 的 factory 被同一个 turn 重跑。
    pub(super) fn apply_click_default(
        &mut self,
        element: usize,
        allow_submit: bool,
        source: EventSource,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        if with_state(|state| state.element_tag(element) == "checkbox") {
            let next = with_state(|state| match state.element_local(element) {
                LocalState::Checkbox { checked } => Some(!checked),
                _ => None,
            });
            let Some(next) = next else {
                return Ok(false);
            };
            let id = with_state(|state| state.elements[element].id);
            let (changed, finalized) = self.change_node_inner(id, next, source)?;
            report.absorb(changed);
            return Ok(finalized);
        }
        if !allow_submit || !with_state(|state| state.is_submit_button(element)) {
            return Ok(false);
        }
        let Some(form) = with_state(|state| state.ancestor_form(element)) else {
            return Ok(false);
        };
        if !with_state(|state| state.has_event(form, EventKind::Submit)) {
            return Ok(false);
        }
        let form = with_state(|state| state.elements[form].id);
        let (submitted, finalized) = self.submit_node_inner(form, source)?;
        report.absorb(submitted);
        Ok(finalized)
    }

    /// 路由一个 typed Intent；窗口/activation 目标先校验再询问处理器。
    ///
    /// 在处理器内再次派发时进入本 turn 的 FIFO 队列，等外层 turn flush 后
    /// 按入队顺序执行；不重入同一棵树的 flush。
    pub fn dispatch_intent(&mut self, intent: Intent) -> Result<TurnReport, DispatchError> {
        {
            let mut state = self.state.borrow_mut();
            if state.phase != Phase::Idle {
                if state.turn.queued_intents.len() >= TurnBudget::DEFAULT.handlers as usize {
                    state.turn.budget_exceeded = true;
                } else {
                    let epoch = state.current_turn_epoch();
                    state
                        .turn
                        .queued_intents
                        .push_back(QueuedIntent { epoch, intent });
                }
                return Ok(TurnReport::default());
            }
        }
        let _turn = self.begin_direct_turn()?;
        self.dispatch_intent_now(intent)
    }

    pub(super) fn dispatch_intent_now(
        &mut self,
        intent: Intent,
    ) -> Result<TurnReport, DispatchError> {
        match intent.payload() {
            IntentPayload::KeyDown {
                key,
                code,
                modifiers,
                repeat,
            } => {
                return self.dispatch_keydown_intent(intent.target(), key, code, modifiers, repeat);
            }
            IntentPayload::Press { caret } => {
                return self.dispatch_press_intent(intent.target(), caret);
            }
            IntentPayload::Click {
                position,
                button,
                click_count,
            } => {
                return match intent.target() {
                    EventTarget::Node(node) => {
                        let state = self.state.clone();
                        context::install(&state, || {
                            with_state(|state| state.element_for_node(node))?;
                            self.route_click(
                                node,
                                intent.source(),
                                position,
                                button,
                                click_count,
                                intent.modifiers(),
                            )
                            .map(|(report, _)| report)
                        })
                    }
                    EventTarget::Window(window) => {
                        if !self.state.borrow().intent_window_usable(window) {
                            return Err(DispatchError::TargetClosed);
                        }
                        Ok(TurnReport::default())
                    }
                    EventTarget::App => Ok(TurnReport::default()),
                };
            }
            IntentPayload::Activate => {}
        }
        match intent.target() {
            EventTarget::Node(_) => Ok(TurnReport::default()),
            EventTarget::Window(window) => {
                if !self.state.borrow().intent_window_usable(window) {
                    return Err(DispatchError::TargetClosed);
                }
                Ok(TurnReport::default())
            }
            EventTarget::App => Ok(TurnReport::default()),
        }
    }

    /// 路由原语：等价于派发一个指针 Click Intent。
    pub fn activate_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.dispatch_intent(Intent::click(node))
    }

    /// Press turn：最近可聚焦祖先获得焦点，text-input 按宿主偏移放置 caret。
    ///
    /// 禁用目标（含禁用祖先）不改变焦点；隐藏或挂起窗口由目标校验拒绝。
    pub(super) fn dispatch_press_intent(
        &mut self,
        target: EventTarget,
        caret: Option<usize>,
    ) -> Result<TurnReport, DispatchError> {
        let EventTarget::Node(node) = target else {
            return Ok(TurnReport::default());
        };
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let path = with_state(|state| state.element_path(element));
            if path
                .iter()
                .any(|element| with_state(|state| state.element_is_disabled(*element)))
            {
                return Ok(TurnReport::default());
            }
            let focusable = path
                .iter()
                .rev()
                .copied()
                .find(|element| with_state(|state| state.is_focusable(*element)));
            let focus_node =
                focusable.map(|element| with_state(|state| state.elements[element].id));
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 焦点/blur 处理器的可见写入可能落在别的树；写入证据只在本次
            // turn 确实提交过任何树时计入，不能只看被按压树的 revision。
            let revision_before = with_state(|state| state.next_tree_revision);
            let writes_before = with_state(State::write_witness);
            let baseline = self.focus_baseline(tree, focusable);
            let mut report = TurnReport::default();
            // 焦点移动的收尾 flush 失败属于本 turn；按压入口返回报告，宿主
            // 记录诊断后继续处理后续消息，不再升级成命令派发错误。
            let moved = with_state(|state| state.focused_in(tree)) != focusable;
            let mut caret_eligible = true;
            let mut finalize = None;
            if moved {
                let result = self.move_focus(tree, focusable);
                caret_eligible = result.is_ok();
                finalize = Some(result);
            }
            if caret_eligible {
                // focus handler 可能写入并重挂载；caret 只落在 flush 后仍然聚焦、
                // 仍是同一个 text-input 的目标上。失败的 flush 没有补发刷新，
                // caret 不能落在未发布的树上。
                if let (Some(focus_node), Some(caret)) = (focus_node, caret)
                    && let Some(focusable) =
                        with_state(|state| state.element_for_node(focus_node).ok())
                    && with_state(|state| state.focused_in(tree)) == Some(focusable)
                    && with_state(|state| state.element_tag(focusable)) == "text-input"
                {
                    let length = with_state(|state| text_length(state.element_local(focusable)));
                    let offset = caret.min(length);
                    let changed = with_state(|state| {
                        let LocalState::TextInput(editor) = state.element_local_mut(focusable)
                        else {
                            return false;
                        };
                        if editor.is_composing() {
                            return false;
                        }
                        let changed = editor.caret != offset
                            || editor.anchor != offset
                            || editor.selection != Some((offset, offset));
                        editor.caret = offset;
                        editor.anchor = offset;
                        editor.selection = Some((offset, offset));
                        editor.history.break_run();
                        if changed {
                            state.mark_element_changed(focusable);
                        }
                        changed
                    });
                    if changed {
                        // caret 落位先提交，让收尾的对账以它为基线；这次
                        // 提交是否构成呈现变化由 turn 开始时的已提交影子
                        // 判定，本地 caret 的移动本身不是证据。
                        if let Some(key) = with_state(|state| state.tree_for_element(focusable)) {
                            with_state(|state| state.commit_tree_revision(key));
                        }
                    }
                }
            }
            if let Some(result) = finalize {
                // 收尾恰好一次，且在 caret 之后：排队 Intent 在 caret 落位后
                // 才 drain，多树的其余失败也仍归属本 turn 的报告。
                self.finish_focus_turn(&mut report, result, baseline);
            } else {
                self.finish_turn_plain(&mut report);
            }
            // 刷新已经运行并失败时 `refresh_tree_once` 仍提交焦点/caret
            // 所在的树；刷新之前的失败（settle/fault）没有新快照，宿主的
            // 已提交帧仍是旧的。提交之后才报错的收尾同样算这次提交。
            // caret 只在 flush 成功时落位，失败路径没有额外的 caret 变化。
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            // 同一收尾在任一树里发布的保留帧也是呈现变化；处理器写入是
            // 等值提交的补充证据，只在本次 turn 确实提交过时计入。reveal
            // 只取已提交帧：caret 落位已由上面的提交进入影子，本地 caret
            // 的移动不另置位。
            let diff = frames.diff_since(Some(tree));
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 一个 keydown turn：capture → closest 普通 handler → bubble → L4 默认。
    pub(super) fn dispatch_keydown_intent(
        &mut self,
        target: EventTarget,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            // `Some` 表示这次 keydown 走了普通路由：reveal 由已提交影子
            // 判定；`None` 是组合中的直接处理，已经在内层按同一影子合并。
            let (mut report, frame) = match target {
                EventTarget::Node(node) => {
                    let element = with_state(|state| state.element_for_node(node))?;
                    if with_state(|state| state.element_local(element).is_composing()) {
                        let report = self.keydown_node_inner(node, key)?;
                        (report, None)
                    } else {
                        let window = with_state(|state| {
                            state.tree_for_element(element).and_then(|tree| match tree {
                                TreeSlot::Window(key) => state.window_ctx(key),
                                TreeSlot::Root => None,
                            })
                        });
                        let (report, frame) = self.route_keydown(
                            Some(element),
                            window,
                            key,
                            code,
                            modifiers,
                            repeat,
                            target,
                        )?;
                        (report, Some(frame))
                    }
                }
                EventTarget::Window(window_target) => {
                    let window = with_state(|state| {
                        state
                            .window_ctx_for_target(window_target)
                            .filter(|_| state.intent_window_usable(window_target))
                    });
                    let Some(window) = window else {
                        return Err(DispatchError::TargetClosed);
                    };
                    let focused =
                        with_state(|state| state.presented_focus_in(TreeSlot::Window(window.key)));
                    // 组合中的按键不进入普通路由与 L4 默认；窗口目标与节点
                    // 目标必须遵守同一条 L0 规则。
                    if let Some(element) = focused
                        && with_state(|state| state.element_local(element).is_composing())
                    {
                        let node = with_state(|state| state.elements[element].id);
                        let report = self.keydown_node_inner(node, key)?;
                        (report, None)
                    } else {
                        // 事件 target 是路由节点：窗口目标有焦点时是焦点
                        // Node，Window 只在没有焦点时作为窗口根 fallback。
                        let event_target = match focused {
                            Some(element) => {
                                EventTarget::Node(with_state(|state| state.elements[element].id))
                            }
                            None => target,
                        };
                        let (report, frame) = self.route_keydown(
                            focused,
                            Some(window),
                            key,
                            code,
                            modifiers,
                            repeat,
                            event_target,
                        )?;
                        (report, Some(frame))
                    }
                }
                EventTarget::App => (TurnReport::default(), None),
            };
            // 路由 keydown 的显露只看两次提交之间的差异：派发前的本地帧
            // 可能带着失败的 turn 留下的未发布位置（失败的组合取消、保留
            // 的文本编辑），不能作为比较基线。节点目标的 caret 默认还可以
            // 移动未持有焦点的输入，已提交的 caret/组合变化一并并入报告。
            // 组合中的直接处理已在 `keydown_node_inner` 里按已提交影子合并，
            // App 目标没有树；两者都不再补充本地探针。
            if let Some(frame) = frame {
                let mut reveal = report.reveal();
                reveal.merge(frame.reveal());
                report.set_reveal(reveal);
            }
            Ok(report)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn route_keydown(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        key: Key,
        code: Code,
        modifiers: Modifiers,
        repeat: bool,
        target: EventTarget,
    ) -> Result<(TurnReport, RoutedKeyFrame), DispatchError> {
        // 禁用子树整次不派发：capture、target、bubble 与 L4 默认都属于派发。
        // 节点目标与窗口目标共用 `hit`（窗口目标是呈现焦点），同一规则优先于
        // 任何 handler；没有焦点时 `hit` 为 `None`，窗口根 fallback 照常运行。
        if let Some(element) = hit
            && with_state(|state| state.element_effectively_disabled(element))
        {
            return Ok((TurnReport::default(), RoutedKeyFrame::default()));
        }
        let path = hit
            .map(|element| with_state(|state| state.element_path(element)))
            .unwrap_or_default();
        // 路由开始时的已提交指纹：收尾提交之后用它和写入证据一起判定
        // changed，而不是把“推进了 revision”本身当成呈现变化。
        let frame_before = hit.and_then(|element| {
            with_state(|state| {
                state
                    .tree_for_element(element)
                    .map(|tree| (tree, state.reveal_probe(tree)))
            })
        });
        // 路由节点自己的完整文本帧。RevealProbe 只有焦点元素的 caret 与
        // preedit，没有文本值：节点目标的 caret 默认作用在不持有焦点的
        // 输入上，值阶段又可能在收尾里发布上一 turn 的模型写入。两者都
        // 是已提交帧的变化，必须按路由节点比较。窗口目标有焦点时 `hit`
        // 就是焦点节点；没有焦点时不存在可比较的元素帧。
        let hit_frame_before = hit.and_then(|element| {
            with_state(|state| {
                let node = state.elements.get(element)?.id;
                text_frame(state, node, element).map(|frame| (element, node, frame))
            })
        });
        // 路由开始时的已提交呈现。失败的 turn 可能把未发布的本地帧留在
        // 树里（组合取消移除、保留的文本编辑），值阶段也可能在这个收尾里
        // 发布上一 turn 的模型写入；派发前后的本地帧不是宿主看到的上一次
        // 提交，changed/reveal 必须与提交时重建的影子比较。
        let routed_tree = hit
            .and_then(|element| with_state(|state| state.tree_for_element(element)))
            .or_else(|| window.map(|window| TreeSlot::Window(window.key)));
        let routed_revision = routed_tree.map(|tree| self.tree_revision(tree));
        let committed_before = routed_tree.and_then(|tree| {
            with_state(|state| state.tree(tree).and_then(|tree| tree.committed.clone()))
        });
        // 被路由元素与提交前焦点元素的身份：caret/selection 变化只在这两个
        // 仍挂载的输入上并入 reveal。
        let routed_identity = hit.and_then(|element| {
            with_state(|state| state.elements.get(element).map(|held| (element, held.id)))
        });
        let focused_before = routed_tree.and_then(|tree| {
            with_state(|state| {
                state
                    .presented_focus_in(tree)
                    .map(|element| (element, state.elements[element].id))
            })
        });
        // 收尾 flush 刷新所有树：别的窗口里上一 turn 未结算的模型写入也会
        // 在这次 turn 里发布。`changed` 描述整次 turn 已提交的呈现，因此
        // 同时记录每棵树的提交水位与影子；reveal 仍只取被路由树的帧。
        let trees_before: Vec<(TreeSlot, u64, Option<Rc<CommittedPresentation>>)> =
            with_state(|state| {
                state
                    .trees
                    .iter()
                    .map(|(key, tree)| (*key, tree.revision, tree.committed.clone()))
                    .collect()
            });
        // caret/selection 默认只改本地位置；收尾没有提交时恢复（见下）。
        let caret_baseline = matches!(
            key,
            Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End | Key::PageUp | Key::PageDown
        )
        .then_some(hit)
        .flatten()
        .and_then(|element| {
            with_state(|state| match state.element_local(element) {
                LocalState::TextInput(editor) => Some(CaretBaseline {
                    node: state.elements[element].id,
                    element,
                    caret: editor.caret,
                    anchor: editor.anchor,
                    selection: editor.selection,
                    dirty: state.tree_dirty_baseline(element),
                }),
                LocalState::Checkbox { .. } | LocalState::None => None,
            })
        });
        let _phase = self.enter_event_phase();
        // 节点/窗口 keydown 处理器可能写状态，而 L4 默认（Tab 遍历、Enter
        // 激活、Backspace/Delete 编辑）会在自己的收尾里先提交这次写入；外层
        // finish_turn 随后看不到 revision 差。记录派发前的写入证据与整次
        // 路由的 revision 水位，收尾后补报“真实处理器写入 + 本 turn 确实
        // 提交过”。证据窗口覆盖到默认动作的收尾 flush 之后：memo 链的后续
        // 跳只在 flush 里重算，提前取样会漏掉它们；默认内部 handler 由各自
        // 的 turn 报告负责。
        let writes_before = with_state(State::write_witness);
        let revision_before = with_state(|state| state.next_tree_revision);
        let mut key_event = KeyEvent::with_details(key, code, modifiers, repeat, target);
        let mut report = TurnReport::default();
        let mut stopped = false;

        for element in &path {
            if let Some(stop) = self.run_key_event(
                *element,
                EventKind::KeyDownCapture,
                &mut key_event,
                &mut report,
            )? && stop
            {
                stopped = true;
                break;
            }
        }
        let mut ran_normal = false;
        if !stopped {
            for element in path.iter().rev() {
                if let Some(stop) =
                    self.run_key_event(*element, EventKind::KeyDown, &mut key_event, &mut report)?
                {
                    ran_normal = true;
                    stopped = stop;
                    break;
                }
            }
        }
        if !stopped
            && !ran_normal
            && let Some(window) = window
            && let Some(stop) = self.run_window_key_event(window, &mut key_event, &mut report)?
        {
            stopped = stop;
        }
        if !stopped {
            for element in path.iter().rev().skip(1) {
                if let Some(stop) = self.run_key_event(
                    *element,
                    EventKind::KeyDownBubble,
                    &mut key_event,
                    &mut report,
                )? && stop
                {
                    stopped = true;
                    break;
                }
            }
        }
        let mut turn_finalized = false;
        if !stopped
            && !key_event.is_consumed()
            && !key_event.prevents_default()
            && !self.turn_budget_exceeded()
        {
            turn_finalized = self.apply_key_default(hit, window, key, modifiers, &mut report)?;
        }
        report.extend_outcome(key_event.is_consumed(), key_event.prevents_default());
        with_state(|state| state.phase = Phase::Idle);
        // 嵌套默认（Tab 的焦点移动、Enter/Space 的 change/submit/激活、
        // Backspace/Delete 的编辑）已经在自己的收尾里刷新并结算了 turn。
        // 再跑收尾会重试失败的 Show/For，把同一个 factory 错误重复写进
        // 报告并重跑用户 factory；这里只补结算本 turn 的其余记录与排队
        // Intent。普通收尾不用 `finish_turn`：它把“推进了 revision”直接
        // 当成 changed，早先失败 turn 遗留的脏帧会让一次等值提交谎报变化。
        if turn_finalized {
            self.drain_turn_state(&mut report);
            self.drain_queued_intents(&mut report);
        } else {
            self.finish_turn_plain(&mut report);
        }
        let committed = with_state(|state| state.next_tree_revision) != revision_before;
        // 路由节点的树是否提交了这次 turn。caret 默认的本地恢复与帧差
        // 判定都按这棵树：另一棵树（例如 handler 写入的另一个窗口）提交
        // 不能让未发布的本地位置留下，也不能把它算成本节点的变化。
        let routed_committed = match (routed_tree, routed_revision) {
            (Some(tree), Some(revision)) => self.tree_revision(tree) != revision,
            _ => false,
        };
        // 未提交的 caret 默认从未发布：把本地位置恢复到默认之前，下一次
        // turn 的基线（caret/anchor/selection）才与已提交帧一致。
        if let Some(baseline) = caret_baseline.as_ref()
            && !routed_committed
        {
            with_state(|state| restore_caret_frame(state, baseline));
        }
        let handler_wrote = with_state(State::write_witness) != writes_before;
        // 提交后的差异按两次已提交影子计算：树里任一文本帧/复选值/焦点/
        // 结构或快照渲染内容（纯文本、属性、样式）的移动都计入
        // changed，caret/组合显露只来自已提交帧。影子总在首次提交时建立；
        // 缺失时回退到派发前后的本地探针（内部不变量的防御路径，正常入口
        // 走不到）。
        let (frame, frame_moved) = match (routed_committed, committed_before.as_deref()) {
            (true, Some(before)) => {
                let after = routed_tree.and_then(|tree| {
                    with_state(|state| state.tree(tree).and_then(|tree| tree.committed.clone()))
                });
                match after {
                    Some(after) => {
                        let frame =
                            committed_routed_frame(before, &after, routed_identity, focused_before);
                        (frame, frame.moved)
                    }
                    // 树在 turn 里被卸载：界面消失本身就是呈现变化。
                    None => (
                        RoutedKeyFrame {
                            moved: true,
                            ..RoutedKeyFrame::default()
                        },
                        true,
                    ),
                }
            }
            (true, None) => live_routed_frame(frame_before.as_ref(), hit_frame_before.as_ref()),
            (false, _) => (RoutedKeyFrame::default(), false),
        };
        // 收尾 flush 也可能在别的树里发布已提交帧（多窗口共享的模型写入）；
        // 本 turn 推进了哪棵树的 revision，就比较哪棵树的影子。
        let mut presentation_moved = frame_moved;
        if committed {
            for (key, revision, before) in &trees_before {
                if Some(*key) == routed_tree {
                    continue;
                }
                let after = with_state(|state| {
                    state
                        .tree(*key)
                        .map(|tree| (tree.revision, tree.committed.clone()))
                });
                let Some((after_revision, after)) = after else {
                    continue;
                };
                if after_revision == *revision {
                    continue;
                }
                presentation_moved |= match (before.as_deref(), after.as_deref()) {
                    (Some(before), Some(after)) => before.differs(after),
                    _ => true,
                };
            }
        }
        // 默认动作（遍历、激活嵌套的 change/click）可能已经提交了整个
        // turn；keydown 处理器自己的可见写入仍随那次提交进入呈现。空
        // handler 与受控对齐不产生写入证据或已提交帧差，保持 silent；
        // 失败的 turn 留下的等值本地帧随之后的提交也不报告。
        if committed && (handler_wrote || presentation_moved) {
            report.mark_changed();
        }
        Ok((report, frame))
    }

    /// 运行一个 keydown 槽；None 表示该阶段没有处理器。
    pub(super) fn run_key_event(
        &mut self,
        element: usize,
        kind: EventKind,
        key_event: &mut KeyEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let Some((event_id, event)) = with_state(|state| state.take_element_event(element, kind))
        else {
            return Ok(None);
        };
        let node = with_state(|state| state.elements[element].id);
        key_event.set_current_target(EventTarget::Node(node));
        let result = invoke_event(event_id, event, |event| match event {
            Event::KeyDown(handler)
            | Event::KeyDownCapture(handler)
            | Event::KeyDownBubble(handler) => handler(key_event),
            _ => HandlerOutcome::Ok,
        });
        let mut stop = false;
        match result {
            Ok(HandlerOutcome::Ok) => {}
            Ok(HandlerOutcome::Err(error)) => {
                report.push_error(TurnError::HandlerFailed(error));
                stop = true;
            }
            Err(panic) => {
                report.push_error(TurnError::HandlerPanicked(panic));
                stop = true;
            }
        }
        Ok(Some(
            stop || key_event.is_consumed() || self.turn_budget_exceeded(),
        ))
    }

    pub(super) fn run_window_key_event(
        &mut self,
        window: WindowCtx,
        key_event: &mut KeyEvent,
        report: &mut TurnReport,
    ) -> Result<Option<bool>, DispatchError> {
        let handler = self
            .state
            .borrow()
            .keydown_handlers
            .get(window.key)
            .cloned();
        let Some(handler) = handler else {
            return Ok(None);
        };
        if self.charge_handler() {
            return Ok(Some(true));
        }
        key_event.set_current_target(window.into());
        let outcome = catch_panic(|| {
            let mut handler = handler.borrow_mut();
            handler(key_event)
        });
        let mut stop = false;
        match outcome {
            Ok(HandlerOutcome::Ok) => {}
            Ok(HandlerOutcome::Err(error)) => {
                report.push_error(TurnError::HandlerFailed(error));
                stop = true;
            }
            Err(panic) => {
                report.push_error(TurnError::HandlerPanicked(panic));
                stop = true;
            }
        }
        Ok(Some(stop || key_event.is_consumed()))
    }

    /// L4 控件默认：只在没有 consume/prevent_default 且没有 handler 错误时运行。
    ///
    /// 返回值表示默认动作是否已经结束本 turn 的收尾（刷新已经运行）：
    /// Tab 的焦点移动、Enter/Space 的 change/submit/激活与 Backspace/Delete
    /// 的编辑都在自己的收尾里提交。调用方这时只结算本 turn 的其余记录与
    /// 排队 Intent，不得再调用 `finish_turn`：失败的 Show/For 仍带 dirty
    /// 标记，重试会重跑用户 factory 并把同一个错误重复记入报告。
    pub(super) fn apply_key_default(
        &mut self,
        hit: Option<usize>,
        window: Option<WindowCtx>,
        key: Key,
        modifiers: Modifiers,
        report: &mut TurnReport,
    ) -> Result<bool, DispatchError> {
        match key {
            Key::Tab => {
                let Some(window) = window else {
                    return Ok(false);
                };
                let (traversed, finalized) = self
                    .traverse_focus_in_inner_with_flush(window, !modifiers.shift())
                    .map_err(|_| DispatchError::TargetClosed)?;
                report.absorb(traversed);
                return Ok(finalized);
            }
            Key::Enter | Key::Space => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                let tag = with_state(|state| state.element_tag(element));
                let mut finalized = false;
                match (key, tag) {
                    (Key::Enter | Key::Space, "button") => {
                        if with_state(|state| {
                            state.has_click_handler(element) || state.is_submit_button(element)
                        }) {
                            let (activated, done) =
                                self.activate_element(element, EventSource::Keyboard)?;
                            report.absorb(activated);
                            finalized = done;
                        }
                    }
                    (Key::Enter | Key::Space, "checkbox") => {
                        let (activated, done) =
                            self.activate_element(element, EventSource::Keyboard)?;
                        report.absorb(activated);
                        finalized = done;
                    }
                    (Key::Enter, "text-input") => {
                        let form = with_state(|state| state.ancestor_form(element));
                        if let Some(form) = form {
                            let form_id = with_state(|state| state.elements[form].id);
                            let has_submit =
                                with_state(|state| state.has_event(form, EventKind::Submit));
                            if has_submit {
                                let (submitted, done) =
                                    self.submit_node_inner(form_id, EventSource::Keyboard)?;
                                report.absorb(submitted);
                                finalized = done;
                            }
                        }
                    }
                    _ => {}
                }
                return Ok(finalized);
            }
            Key::Backspace | Key::Delete => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                if with_state(|state| state.element_tag(element)) != "text-input"
                    || with_state(|state| state.element_effectively_disabled(element))
                {
                    return Ok(false);
                }
                let id = with_state(|state| state.elements[element].id);
                let (edited, finalized) = if key == Key::Backspace {
                    self.backspace_node_inner(id, false)?
                } else {
                    self.delete_forward_node_inner(id, false)?
                };
                // 归约器没有可删除内容时不派发、也不提交；`changed` 只来自
                // 这次编辑实际提交的 revision（`absorb` 会合并它）。
                report.absorb(edited);
                return Ok(finalized);
            }
            Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown => {
                let Some(element) = hit else {
                    return Ok(false);
                };
                if with_state(|state| state.element_tag(element)) != "text-input"
                    || with_state(|state| state.element_effectively_disabled(element))
                {
                    return Ok(false);
                }
                // 只标脏元素；`changed` 由随后的收尾提交判定。刷新之前失败的
                // 收尾不会发布 caret 帧，不能在这里提前置位。
                if with_state(|state| state.move_text_caret(element, key, modifiers.shift())) {
                    with_state(|state| state.mark_element_changed(element));
                }
            }
            _ => {}
        }
        Ok(false)
    }

    /// 先取事件再进入 Event 阶段：被拒绝的派发不会把运行时留在 Event 阶段。
    pub(super) fn take_node_event(
        &mut self,
        node: NodeId,
        element: usize,
        kind: EventKind,
        operation: NodeOperation,
    ) -> Result<(usize, Event), DispatchError> {
        let Some(taken) = with_state(|state| state.take_element_event(element, kind)) else {
            return Err(DispatchError::WrongKind { node, operation });
        };
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        Ok(taken)
    }

    /// label 只是查找助手：解析到 Node ID 后与原生派发共用同一条路径。
    pub(super) fn dispatch_label<T>(
        &mut self,
        target: FindTarget,
        not_found: &'static str,
        wrong_kind: &'static str,
        dispatch: impl FnOnce(&mut Self, NodeId) -> Result<T, DispatchError>,
    ) -> Result<T, MountError> {
        let Some(node) = self.label_node(&target) else {
            return Err(MountError::Component(not_found));
        };
        dispatch(self, node).map_err(|error| match error {
            DispatchError::UnknownNode(_) | DispatchError::StaleNode(_) => {
                MountError::Component(not_found)
            }
            DispatchError::Hidden(_) => MountError::Component(HIDDEN_TARGET),
            DispatchError::Suspended(_) => MountError::Component(SUSPENDED_TARGET),
            DispatchError::WrongKind { .. } => MountError::Component(wrong_kind),
            DispatchError::Rejected { reason, .. } => MountError::Component(reason),
            DispatchError::Command(error) => error,
            DispatchError::Panic(panic) => MountError::Panic(panic),
            DispatchError::TargetClosed => MountError::Component("target is closed"),
            DispatchError::Reentrant => {
                MountError::Component("a direct primitive cannot run inside an active turn")
            }
            DispatchError::BudgetExceeded(_) => {
                MountError::Component("the turn budget was exceeded")
            }
        })
    }

    pub(super) fn label_node(&self, target: &FindTarget) -> Option<NodeId> {
        let state = self.state.borrow();
        let element = state.find_element(target)?;
        Some(state.elements[element].id)
    }

    /// label 助手的整体值替换；视为外部替换并清空该输入的撤销/重做历史。
    ///
    /// 它仍然派发一次 `on:input`，应用模型保持值的权威；handler 错误与 panic
    /// 进入返回的 turn 报告。`changed`/`reveal` 只与 turn 开始时的已提交
    /// 影子比较：绑定丢弃的替换、被对齐回已提交帧的保留本地状态与整体
    /// 替换（包括等值替换）移动的已提交 caret 都由这次提交的帧差判定。
    /// 收尾在刷新之前失败时替换从未发布，本地帧回到 turn 前值。
    pub fn input(&mut self, label: &str, value: &str) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let target = FindTarget::Label(label.to_owned());
        let state = self.state.clone();
        context::install(&state, || {
            let Some(element) = with_state(|state| state.find_element(&target)) else {
                return Err(MountError::Component("input target not found"));
            };
            if !with_state(|state| state.element_is_visible(element)) {
                return Err(MountError::Component(HIDDEN_TARGET));
            }
            if !with_state(|state| state.element_accepts_input(element)) {
                return Err(MountError::Component(SUSPENDED_TARGET));
            }
            if with_state(|state| state.element_local(element).is_composing()) {
                return Err(MountError::Component("text input is composing"));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布别的输入早先失败的 turn 保留的帧；turn 开始
            // 时的已提交影子才是宿主看到的上一次提交。
            let frames = CommittedFrameBaseline::capture();
            // 外部整体替换先写本地值；受控绑定可能在收尾里把它对齐回原值。
            // turn 前的本地帧只用于未提交收尾的恢复（值、caret、anchor 与
            // selection），不是 changed/reveal 的比较基线。
            let before = with_state(|state| match state.element_local(element) {
                LocalState::TextInput(editor) => Some(TextSnapshot {
                    value: editor.value.clone(),
                    caret: editor.caret,
                    anchor: editor.anchor,
                    selection: editor.selection,
                }),
                LocalState::Checkbox { .. } | LocalState::None => None,
            });
            // `update_local` 会标脏树；失败的收尾恢复本地帧时一并回滚。
            let dirty = with_state(|state| state.tree_dirty_baseline(element));
            let Some((event_id, event)) =
                with_state(|state| state.take_element_event(element, EventKind::Input))
            else {
                return Err(MountError::Component("input target not found"));
            };
            // 事件槽与 Event 阶段必须在 handler panic 时也恢复；guard 只
            // 兜住没有走到 Idle 收尾的出口。
            let _phase = self.enter_event_phase();
            with_state(|state| {
                if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                    editor.history.clear();
                }
                state.update_local(element, LocalUpdate::Input(value.to_owned()));
            });
            let node = with_state(|state| state.elements[element].id);
            let mut input = InputEvent::new(EventSource::Accessibility, node, value.to_owned());
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_input_event(event_id, event, &mut input);
            let mut report = TurnReport::default();
            let panicked = record_handler_outcome(outcome, &mut report);
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            // 处理器写入证据在收尾 flush 之后比较：memo 链的后续跳在 flush
            // 里重算，提前比较会漏掉它们。
            let restore_failed = |before: &Option<TextSnapshot>| {
                if let Some(before) = before {
                    with_state(|state| restore_text_frame(state, node, element, before, dirty));
                }
            };
            if panicked {
                // handler panic 不取消 flush：第一棵失败树与其余树一样进入
                // 本 turn 的报告，不能把首错丢在 `finish_command` 的返回值里。
                // 整体替换不会被 handler panic 撤销；changed/reveal 跟随
                // 实际提交，而不是收尾是否报错。
                let finish = self.finish_command_changed();
                if let Some(error) = finish.error {
                    report.push_error(turn_error_from_mount(error));
                }
                if !finish.committed {
                    // 刷新之前失败：替换从未发布。恢复 turn 前的帧，下一次
                    // turn 的基线不会被未发布的本地值污染。
                    restore_failed(&before);
                }
                self.drain_turn_state(&mut report);
                let committed = finish.committed;
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                // 已提交影子是唯一的变化证据；处理器写入只是等值提交的
                // 补充证据。reveal 只取已提交帧。
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                // 处理器内排队的 Intent 在 changed/reveal 证据取样之后按
                // FIFO 执行：嵌套 turn 自己的写入与提交不冒充本次替换的
                // 变化证据。
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            // 只有收尾提交了新 revision，且已提交影子不同于 turn 开始，
            // 或处理器写入了已挂载的可见状态，才是呈现变化。绑定丢弃的
            // 替换与对齐回已提交帧的保留本地状态都保持静默。
            let committed = self.finish_turn_committed(&mut report);
            if !committed {
                restore_failed(&before);
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 在 caret/selection 处插入文本；一次编辑恰好派发一次 `on:input`。
    ///
    /// 连续的单字符插入合并为一个有界撤销步（ADR-0014）；多字符插入结束当前步。
    pub fn insert_text_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        self.type_text_node(node, text)
    }

    /// 宿主可打印字符默认：执行一次插入编辑与一次 `on:input`，返回 turn 报告。
    ///
    /// 不形成 `Input` intent；headless 与 Win32 宿主共用这条路径。handler 的
    /// `Err` 或 panic 进入报告：`Err` 保留已提交的编辑，panic 撤销尚未结算的
    /// 本地编辑，并保持事件槽可复用。
    pub fn type_text_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::InsertText,
                Edit::Insert(text),
                EventSource::Keyboard,
                true,
            )
            .map(|(report, _)| report)
        })
    }

    /// 整体替换文本输入的已提交值；一次编辑、一次 `on:input`，caret 到末尾。
    ///
    /// 与 `input` 的外部替换语义不同，这次替换保留既有撤销/重做历史，并作为
    /// 一条新的撤销记录；新值与当前值相同时是静默无操作。组合中、禁用或
    /// 非文本输入的目标被拒绝。
    pub fn replace_text_node(
        &mut self,
        node: NodeId,
        value: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::SetValue,
                Edit::Replace(value),
                EventSource::Accessibility,
                true,
            )
            .map(|(report, _)| report)
        })
    }

    /// 删除 selection，或 caret 前一个字符；没有可删除内容时是不派发事件的无操作。
    pub fn backspace_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.backspace_node_inner(node, true)
            .map(|(report, _)| report)
    }

    /// Backspace 默认在 Event 阶段复用；重入门禁由外层原语负责。只有公开
    /// 原语在收尾后 drain 排队 Intent，routed keydown 的默认把 drain 留给
    /// 外层 keydown turn。返回值附带本次编辑是否已经运行 turn 收尾。
    pub(super) fn backspace_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::Backspace,
                Edit::Backspace,
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }

    /// 删除 selection，或 caret 后一个字符；没有可删除内容时是不派发事件的无操作。
    pub fn delete_forward_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.delete_forward_node_inner(node, true)
            .map(|(report, _)| report)
    }

    /// Delete 默认在 Event 阶段复用；重入门禁由外层原语负责。只有公开
    /// 原语在收尾后 drain 排队 Intent，routed keydown 的默认把 drain 留给
    /// 外层 keydown turn。返回值附带本次编辑是否已经运行 turn 收尾。
    pub(super) fn delete_forward_node_inner(
        &mut self,
        node: NodeId,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            self.apply_text_edit(
                node,
                element,
                NodeOperation::DeleteForward,
                Edit::DeleteForward,
                EventSource::Keyboard,
                drain_intents,
            )
        })
    }

    /// 设置折叠 caret；偏移按字符夹取到当前值，不派发事件。
    pub fn set_caret_node(
        &mut self,
        node: NodeId,
        offset: usize,
    ) -> Result<TurnReport, DispatchError> {
        self.place_selection(node, NodeOperation::SetCaret, Movement::Caret(offset))
    }

    /// 设置 selection；起点终点按字符夹取并归一化，不派发事件。
    pub fn set_selection_node(
        &mut self,
        node: NodeId,
        start: usize,
        end: usize,
    ) -> Result<TurnReport, DispatchError> {
        self.place_selection(
            node,
            NodeOperation::SetSelection,
            Movement::Selection(start, end),
        )
    }

    /// 选中全部文本；caret 停在末尾，不派发事件。
    pub fn select_all_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.place_selection(node, NodeOperation::SelectAll, Movement::SelectAll)
    }

    pub(super) fn place_selection(
        &mut self,
        node: NodeId,
        operation: NodeOperation,
        movement: Movement,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let mut state = self.state.borrow_mut();
        let element = state.element_for_node(node)?;
        state.require_editable_text_input(node, element, operation)?;
        let key = state.tree_for_element(element);
        let reveal_before = key.map(|key| state.reveal_probe(key));
        let length = text_length(state.element_local(element));
        let (anchor, focus) = match movement {
            Movement::Caret(offset) => {
                let offset = offset.min(length);
                (offset, offset)
            }
            Movement::Selection(anchor, focus) => (anchor.min(length), focus.min(length)),
            Movement::SelectAll => (0, length),
        };
        let selection = Some((anchor.min(focus), anchor.max(focus)));
        let changed = {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                unreachable!("require_editable_text_input validated the input");
            };
            // 折叠选择的 `None` 与 `Some((c, c))` 是同一位置：已提交文本帧
            // （`TextFrame`）也这样归一化，按位置比较才不会把编码差异当成变化。
            let stored = editor.selection.filter(|(start, end)| start != end);
            let placed = selection.filter(|(start, end)| start != end);
            editor.caret != focus || editor.anchor != anchor || stored != placed
        };
        // 等位重复写入不改本地帧：否则未提交的 selection 编码会在之后任何
        // 一次同树提交重建快照时随它发布，成为本 turn 没有报告过的变化。
        if changed {
            set_local_selection(state.element_local_mut(element), anchor, focus);
        }
        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
            editor.history.break_run();
        }
        // 直接 selection 原语不经过 refresh；只有编辑位置真的变化、且这次
        // 提交推进了 revision，宿主可见的文本帧才变了。等位重复写入不提交，
        // 也不报告变化。
        let mut report = TurnReport::default();
        if changed {
            state.mark_element_changed(element);
            if key.is_some_and(|key| state.commit_tree_revision(key)) {
                report.mark_changed();
            }
        }
        if let (Some(key), Some(before)) = (key, reveal_before) {
            let after = state.reveal_probe(key);
            report.set_reveal(RevealProbe::diff(&before, &after));
        }
        Ok(report)
    }

    /// `drain_intents` 由公开编辑入口设置：routed keydown 的 Backspace/
    /// Delete 默认复用本函数，但外层 keydown turn 会在自己的收尾里 drain，
    /// 这里不能提前执行排队 Intent。
    ///
    /// 返回值附带本次调用是否已经运行了 turn 收尾（刷新）：无操作归约只
    /// 结算 turn 状态、不刷新；其余路径都在这里恰好收尾一次。routed keydown
    /// 的默认据此跳过自己的收尾，避免对失败的 factory 再跑一遍。
    pub(super) fn apply_text_edit(
        &mut self,
        node: NodeId,
        element: usize,
        operation: NodeOperation,
        edit: Edit<'_>,
        source: EventSource,
        drain_intents: bool,
    ) -> Result<(TurnReport, bool), DispatchError> {
        with_state(|state| state.require_editable_text_input(node, element, operation))?;
        let tree = with_state(|state| state.tree_for_element(element));
        // 收尾 flush 可能发布早先失败 turn 保留的帧：受控输入把编辑写回
        // 原值、等值替换丢弃时，本元素的完整帧可能不变，但同一棵树（或
        // 另一棵树）的保留帧会在这份 flush 里进入呈现。turn 开始时的已
        // 提交影子才是宿主看到的上一次提交，也是 changed/reveal 的唯一
        // 比较基线；本地 turn 前帧只用于未提交收尾的恢复。
        let frames = CommittedFrameBaseline::capture();
        let (before, caret, selection) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                unreachable!("require_editable_text_input validated the input");
            };
            let before = TextSnapshot {
                value: editor.value.clone(),
                caret: editor.caret,
                anchor: editor.anchor,
                selection: editor.selection,
            };
            (before, editor.caret, editor.selection)
        });
        // `dispatch_text_edit` 会标脏树与值节点；恢复本地帧的路径把树级
        // 标记一并回滚，值节点留给值阶段对账。
        let dirty = with_state(|state| state.tree_dirty_baseline(element));
        let kind = match edit {
            Edit::Insert(text) => {
                let mut scalars = text.chars();
                match (scalars.next(), scalars.next()) {
                    (Some(scalar), None) => EditKind::Typing(scalar),
                    _ => EditKind::Boundary,
                }
            }
            Edit::Replace(_) | Edit::Backspace | Edit::DeleteForward => EditKind::Boundary,
        };
        let Some(outcome) = text_edit::apply(&before.value, caret, selection, edit) else {
            // 归约器判定为无操作：本地帧与已提交帧都不动，不请求显露。
            let mut report = TurnReport::default();
            self.drain_turn_state(&mut report);
            if drain_intents {
                self.drain_queued_intents(&mut report);
            }
            // 归约器没有可编辑内容：没有运行刷新，外层 turn 仍要收尾。
            return Ok((report, false));
        };
        let text_edit::EditOutcome {
            value: new_value,
            caret: next_caret,
        } = outcome;
        let (event_id, event) = self.take_node_event(node, element, EventKind::Input, operation)?;
        with_state(|state| {
            if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                editor.caret = next_caret;
                editor.anchor = next_caret;
                editor.selection = None;
            }
            state.dispatch_text_edit(element, &new_value);
        });
        // 事件槽与 Event 阶段必须在 handler panic 时也恢复；panic 撤销这次
        // 尚未结算的本地编辑，handler `Err` 则保留已提交的编辑。
        let mut input = InputEvent::new(source, node, new_value.clone());
        let writes_before = with_state(State::write_witness);
        let outcome = invoke_input_event(event_id, event, &mut input);
        let mut report = TurnReport::default();
        let panicked = record_handler_outcome(outcome, &mut report);
        report.set_outcome(input.is_consumed(), input.prevents_default());
        with_state(|state| state.phase = Phase::Idle);
        if panicked {
            with_state(|state| abort_text_dispatch_if_current(state, node, element));
            // 与 input() 相同：panic 之后仍完整 flush，首棵失败树也要进入
            // 本 turn 的报告，而不是被收尾返回值丢弃。受控输入由 `value`
            // 绑定在收尾里还原；先把本地编辑恢复到 turn 前帧，回滚的 caret
            // 才停在原处而不是被夹到半个回滚位置。未绑定输入没有模型可回
            // 滚：已提交的输入文本保留，按提交帧的完整差异置位。
            if with_state(|state| text_input_has_value_binding(state, element)) {
                with_state(|state| restore_text_frame(state, node, element, &before, dirty));
            }
            let finish = self.finish_command_changed();
            if let Some(error) = finish.error {
                report.push_error(turn_error_from_mount(error));
            }
            if !finish.committed {
                // 刷新之前失败：这次编辑从未发布，恢复 turn 前帧，下一次
                // turn 的基线不会被未发布的本地值污染。
                with_state(|state| restore_text_frame(state, node, element, &before, dirty));
            }
            self.drain_turn_state(&mut report);
            // 处理器证据在收尾 flush 之后比较：memo 链的后续跳只在 flush
            // 里重算，提前比较会漏掉它们。已提交影子是唯一的变化证据。
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (finish.committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            if drain_intents {
                // 排队 Intent 在 changed/reveal 证据取样之后执行。
                self.drain_queued_intents(&mut report);
            }
            return Ok((report, true));
        }
        let finish = self.finish_command_changed();
        if let Some(error) = finish.error {
            // 命令失败不放弃派发：本地编辑仍待结算，之后 turn 的删除是
            // 投递滞后，本地文本保留到卸载。只有处理器 panic 与组合提交
            // 发布前的回滚放弃派发。
            report.push_error(turn_error_from_mount(error));
            self.drain_turn_state(&mut report);
            // 刷新可能在提交这次编辑之后才失败：已提交的帧仍然呈现并按
            // 提交请求显露；未提交的本地编辑没有新帧，也不请求显露。
            // 未提交的本地文本按既有语义保留在编辑器里（之后的值变化
            // 仍按外部替换处理），不在这里回滚。
            let diff = frames.diff_since(tree);
            if finish.committed {
                // 提交帧与 turn 开始时的已提交帧相同（受控绑定把编辑写回
                // 原值、caret 也没有移动）时，提交本身不是呈现变化。
                let handler_wrote = with_state(State::write_witness) != writes_before;
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            if drain_intents {
                // 排队 Intent 在 changed/reveal 证据取样之后执行。
                self.drain_queued_intents(&mut report);
            }
            return Ok((report, true));
        }
        let committed = finish.committed;
        // 结算可能卸载这个输入；只有同一个 NodeId 仍是占用者时才夹取偏移。
        with_state(|state| {
            if state.element_is_current(element, node) {
                clamp_local_edit(state, element);
            }
        });
        // 编辑的本地状态已经标脏；变化证据只看 turn 开始时的已提交影子。
        // 受控绑定把编辑写回原值且 caret 未移动时，已提交帧不变，保持静默。
        let handler_wrote = with_state(State::write_witness) != writes_before;
        self.record_text_edit(node, element, before, kind);
        let diff = frames.diff_since(tree);
        if diff.moved || (committed && handler_wrote) {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        self.drain_turn_state(&mut report);
        if drain_intents {
            self.drain_queued_intents(&mut report);
        }
        Ok((report, true))
    }

    /// 把一次编辑前后的编辑器状态记入该输入自己的历史。
    ///
    /// 只记录仍然挂载的元素；同一命令内结算的归一化值已经写回编辑器，
    /// 因此条目以提交后的文本为准；提交前后值相同的编辑不产生条目。
    pub(super) fn record_text_edit(
        &mut self,
        node: NodeId,
        element: usize,
        before: TextSnapshot,
        kind: EditKind,
    ) {
        with_state(|state| {
            if !state.element_is_current(element, node) {
                return;
            }
            let Some(after) = text_snapshot(state.element_local(element)) else {
                return;
            };
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return;
            };
            editor.history.record(before, after, kind);
        });
    }

    /// 撤销该输入最近一个撤销步；空栈是静默无操作。
    ///
    /// 连续单字符插入可能已合并为一个撤销步。撤销通过一次 `on:input` 写回该步
    /// 开始前的值，应用模型仍是值的权威。精确恢复 caret/anchor/selection 只对
    /// 原样提交值的处理器成立。
    pub fn undo_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.apply_history(node, NodeOperation::Undo, HistoryDirection::Undo)
    }

    /// 重做该输入最近一个被撤销的撤销步；空栈是静默无操作。
    ///
    /// 重做同样通过一次 `on:input` 写回，恢复的是该步提交后的状态；合并 run
    /// 的重做仍是一步。
    pub fn redo_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        self.apply_history(node, NodeOperation::Redo, HistoryDirection::Redo)
    }

    pub(super) fn apply_history(
        &mut self,
        node: NodeId,
        operation: NodeOperation,
        direction: HistoryDirection,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| state.require_editable_text_input(node, element, operation))?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的比较基线。
            let frames = CommittedFrameBaseline::capture();
            // 派发的 turn 前本地帧：失败的撤销/重做恢复到这里，下一次派发
            // 才从与本地状态一致的基线开始；它不是已提交帧的比较基线。
            let current = with_state(|state| {
                text_snapshot(state.element_local(element))
                    .expect("require_editable_text_input validated the input")
            });
            // 撤销/重做后继续输入必须开启新的 run，不能并入更早的条目。
            with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_editable_text_input validated the input");
                };
                editor.history.break_run();
            });
            let entry = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local(element) else {
                    unreachable!("require_editable_text_input validated the input");
                };
                match direction {
                    HistoryDirection::Undo => editor.history.undo.back(),
                    HistoryDirection::Redo => editor.history.redo.back(),
                }
                .cloned()
            });
            let Some(entry) = entry else {
                // 空历史栈是静默无操作：没有本地变化可提交，不请求显露。
                let mut report = TurnReport::default();
                self.drain_turn_state(&mut report);
                self.drain_queued_intents(&mut report);
                return Ok(report);
            };
            let target = match direction {
                HistoryDirection::Undo => entry.before.clone(),
                HistoryDirection::Redo => entry.after.clone(),
            };
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Input, operation)?;
            // 派发会标脏树；被拒绝的撤销/重做把本地帧恢复后，树级标记也要
            // 回到 turn 前，否则下一次普通收尾会提交一棵等值的树。
            let dirty = with_state(|state| state.tree_dirty_baseline(element));
            let length = target.value.chars().count();
            let (caret, anchor, selection) = (
                target.caret.min(length),
                target.anchor.min(length),
                target
                    .selection
                    .map(|(start, end)| text_edit::normalized_range(start, end, length)),
            );
            with_state(|state| {
                if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                    editor.caret = caret;
                    editor.anchor = anchor;
                    editor.selection = selection;
                }
                state.dispatch_text_edit(element, &target.value);
            });
            let mut input = InputEvent::new(EventSource::Keyboard, node, target.value.clone());
            let mut report = TurnReport::default();
            // 处理器写入证据在派发前取、在收尾 flush 之后比较：memo 链的
            // 后续跳只在 flush 里重算。失败的撤销/重做同样按这份证据判断
            // handler 在失败前写下的绑定值是否随收尾进入呈现。
            let writes_before = with_state(State::write_witness);
            let failed =
                record_handler_stop(invoke_input_event(event_id, event, &mut input), &mut report)
                    || self.turn_budget_exceeded();
            report.set_outcome(input.is_consumed(), input.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            if failed {
                with_state(|state| {
                    if state.element_is_current(element, node) {
                        abort_text_dispatch(state, element);
                        if let LocalState::TextInput(editor) = state.element_local_mut(element) {
                            editor.restore_dispatch(&current);
                        }
                        state.restore_tree_dirty(dirty);
                    }
                });
            }
            let finish = self.finish_command_changed();
            let committed = finish.committed;
            if let Some(error) = finish.error {
                report.push_error(turn_error_from_mount(error));
                // 命令失败不放弃派发：处理器已经接受的目标值在之后的
                // turn 里仍可结算。未发布的本地目标值回到 turn 前帧，
                // 下一次 turn 的基线不会被未发布的本地值污染。
                if !failed && !committed {
                    with_state(|state| restore_text_frame(state, node, element, &current, dirty));
                }
            }
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if failed {
                // 派发已被拒绝并恢复：本地状态回到派发前的值，收尾的提交
                // 可能只是这次恢复的临时脏标记，不是呈现变化。handler 在
                // 失败前写下的可见状态若随收尾提交，仍按写入证据置位；
                // 只有已提交影子相同且没有写入证据时才保持沉默。收尾在
                // 同一 flush 里发布的保留帧同样是呈现变化。
                self.drain_turn_state(&mut report);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                    report.merge_reveal(diff.reveal);
                }
                // 证据取样之后再执行处理器内排队的 Intent。
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            // 撤销/重做只有在收尾真的提交了目标帧之后才算应用：未提交的
            // 本地目标已经恢复，历史栈也必须留在原处。否则条目会被静默
            // 消费，下一次撤销/重做跳过仍是已提交状态的中间条目。
            if committed {
                with_state(|state| {
                    if !state.element_is_current(element, node) {
                        return;
                    }
                    clamp_local_edit(state, element);
                    let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                        return;
                    };
                    match direction {
                        HistoryDirection::Undo => {
                            if editor.history.pop_undo().is_some() {
                                editor.history.push_redo(entry);
                            }
                        }
                        HistoryDirection::Redo => {
                            if editor.history.pop_redo().is_some() {
                                editor.history.push_undo(entry);
                            }
                        }
                    }
                });
                // 撤销/重做通过一次派发写回目标状态；收尾提交了不同的已
                // 提交帧（本元素或同一 flush 里的保留帧）才是呈现变化。
                // reveal 只取已提交帧。
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            }
            self.drain_turn_state(&mut report);
            // 证据取样之后再执行处理器内排队的 Intent。
            self.drain_queued_intents(&mut report);
            Ok(report)
        })
    }

    /// 开始一次本地 composition；preedit 只进入编辑器，不写入模型。
    pub fn compose_start(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            Self::compose_start_node,
        )
    }

    /// 按 Node ID 开始组合；目标必须是文本输入且未在组合中。
    ///
    /// handler 的 `Err` 与 panic 进入返回的报告；本地组合状态已经建立。
    pub fn compose_start_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_enabled_text_input(node, element, NodeOperation::CompositionStart)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let (caret, selection) = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_enabled_text_input validated the input");
                };
                if editor.is_composing() {
                    return Err(DispatchError::Rejected {
                        node,
                        operation: NodeOperation::CompositionStart,
                        reason: "text input is already composing",
                    });
                }
                editor.composition = Some(Composition {
                    base_caret: editor.caret,
                    base_anchor: editor.anchor,
                    base_selection: editor.selection,
                    preedit: String::new(),
                });
                editor.history.break_run();
                Ok((editor.caret, editor.selection))
            })?;
            with_state(|state| state.mark_element_changed(element));
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let mut payload = CompositionEvent::new(
                node,
                CompositionPhase::Start,
                String::new(),
                caret,
                selection,
            );
            let mut report = TurnReport::default();
            if let Some(outcome) =
                self.invoke_element_outcome(element, EventKind::CompositionStart, |event| {
                    match event {
                        Event::CompositionStart(handler) => handler(&mut payload),
                        _ => HandlerOutcome::Ok,
                    }
                })
            {
                record_handler_outcome(outcome, &mut report);
            }
            report.set_outcome(payload.is_consumed(), payload.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 更新编辑器本地的 preedit；caret 跟随 preedit 末尾，模型保持不变。
    pub fn compose_update(&mut self, label: &str, preedit: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            move |runtime, node| runtime.compose_update_node(node, preedit),
        )
    }

    /// 按 Node ID 更新 preedit；目标必须已在组合中。
    pub fn compose_update_node(
        &mut self,
        node: NodeId,
        preedit: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_enabled_text_input(node, element, NodeOperation::CompositionUpdate)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 相同的 preedit 不标脏本元素；但收尾 flush 仍可能发布早先失败
            // turn 保留的帧，changed 必须与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            let (caret, selection, preedit_changed) = with_state(|state| {
                let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                    unreachable!("require_enabled_text_input validated the input");
                };
                let Some(composition) = editor.composition.as_mut() else {
                    return Err(DispatchError::Rejected {
                        node,
                        operation: NodeOperation::CompositionUpdate,
                        reason: "text input is not composing",
                    });
                };
                let previous_preedit = composition.preedit.clone();
                let (previous_caret, previous_anchor, previous_selection) =
                    (editor.caret, editor.anchor, editor.selection);
                composition.preedit = preedit.to_owned();
                let caret = composition.base_range().0 + preedit.chars().count();
                editor.caret = caret;
                editor.anchor = caret;
                editor.selection = None;
                let changed = previous_preedit != preedit
                    || previous_caret != caret
                    || previous_anchor != caret
                    // 折叠选择的 `Some((c, c))` 与 `None` 是同一呈现位置。
                    || previous_selection.is_some_and(|(start, end)| start != end);
                Ok((caret, editor.selection, changed))
            })?;
            // 重复提交同一个 preedit 不改变本地帧；不标脏就没有可提交的
            // 呈现变化，changed/reveal 保持沉默。
            if preedit_changed {
                with_state(|state| state.mark_element_changed(element));
            }
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let mut payload = CompositionEvent::new(
                node,
                CompositionPhase::Update,
                preedit.to_owned(),
                caret,
                selection,
            );
            let mut report = TurnReport::default();
            if let Some(outcome) =
                self.invoke_element_outcome(element, EventKind::CompositionUpdate, |event| {
                    match event {
                        Event::CompositionUpdate(handler) => handler(&mut payload),
                        _ => HandlerOutcome::Ok,
                    }
                })
            {
                record_handler_outcome(outcome, &mut report);
            }
            report.set_outcome(payload.is_consumed(), payload.prevents_default());
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 候选确认：用 `text` 替换组合区间，清除 preedit 并派发一次 `on:input`。
    pub fn compose_commit(&mut self, label: &str, text: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            move |runtime, node| runtime.compose_commit_node(node, text),
        )
    }

    /// 按 Node ID 确认候选；只有组合中的文本输入接受该操作。
    pub fn compose_commit_node(
        &mut self,
        node: NodeId,
        text: &str,
    ) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            with_state(|state| {
                state.require_enabled_text_input(
                    node,
                    element,
                    NodeOperation::CompositionCommit,
                )?;
                state.require_composing_text_input(node, element, NodeOperation::CompositionCommit)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // `require_composing_text_input` 保证这里一定有组合；`commit_composition`
            // 在派发任何处理器之前就取走了 preedit。因此只要收尾提交了新帧，
            // 这个帧必然包含 preedit 移除——放弃派发（处理器 panic）与提交
            // 后报错都按同一条件报告。收尾 flush 也可能发布别处保留的帧，
            // changed 与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            let baseline = with_state(|state| composition_baseline(state, node, element));
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            let (before, mut report, abandoned) = match self.commit_composition(node, element, text)
            {
                Ok(done) => done,
                Err(error) => {
                    with_state(|state| state.phase = Phase::Idle);
                    return Err(error);
                }
            };
            let finish = self.leave_event_phase_changed();
            let committed = finish.committed;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if let Some(error) = finish.error {
                // 组合结束/`on:input` 的处理器报告已经写进 `report`；
                // 收尾 flush 的错误与 `input()`/`apply_text_edit` 一样
                // 并入同一份报告，不能把已记录的 HandlerFailed/
                // HandlerPanicked 丢掉。已发布的提交保留派发：命令失败
                // 不放弃尚未结算的本地编辑。未发布的提交已经把本地帧
                // 回滚到提交前，派发文本不在编辑器里，随回滚一起放弃，
                // 避免之后的值阶段结算一个用户看不到的编辑。处理器
                // panic 已在 `commit_composition` 里放弃过，不能重复：
                // 再次放弃会弹掉更早的待结算编辑；放弃只作用于当前
                // 派发，更早的编辑保留自己的投递滞后。
                if !abandoned && !committed {
                    with_state(|state| abort_text_dispatch_if_current(state, node, element));
                }
                report.push_error(turn_error_from_mount(error));
                self.drain_turn_state(&mut report);
                // 收尾在提交组合编辑之后才报错时，新帧已经进入呈现并包含
                // preedit 移除；刷新之前失败没有新帧，不请求显露，本地
                // 组合帧回到 turn 前。
                if committed {
                    if diff.moved || handler_wrote {
                        report.mark_changed();
                    }
                    report.merge_reveal(diff.reveal);
                } else {
                    self.restore_unpublished_composition(node, element, baseline.as_ref());
                }
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            if abandoned {
                // 与 `apply_text_edit` 的 panic 路径一致：派发已被放弃，收尾
                // 刷新把编辑器带回最后已提交值；这次编辑不再夹取偏移或记入
                // 历史。已提交帧仍包含 preedit 移除，changed 按提交报告；
                // 未提交时恢复 turn 前的组合帧。
                self.drain_turn_state(&mut report);
                if committed {
                    if diff.moved || handler_wrote {
                        report.mark_changed();
                    }
                    report.merge_reveal(diff.reveal);
                } else {
                    self.restore_unpublished_composition(node, element, baseline.as_ref());
                }
                self.drain_queued_intents(&mut report);
                return Ok(report);
            }
            with_state(|state| {
                if state.element_is_current(element, node) {
                    clamp_local_edit(state, element);
                }
            });
            if let Some(before) = before {
                self.record_text_edit(node, element, before, EditKind::Boundary);
            }
            // 与文本编辑相同：收尾提交了不同的已提交帧（本输入的 preedit
            // 移除或同一 flush 里别处保留的帧）才是呈现变化与显露。
            if committed {
                if diff.moved || handler_wrote {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
            } else {
                self.restore_unpublished_composition(node, element, baseline.as_ref());
            }
            self.drain_turn_state(&mut report);
            // 组合结束与 `on:input` 处理器内排队的 Intent 在证据取样之后执行。
            self.drain_queued_intents(&mut report);
            Ok(report)
        })
    }

    /// 取消组合：丢弃 preedit，恢复组合开始时的 caret/selection，不派发 `on:input`。
    pub fn compose_cancel(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "composition target not found",
            "composition target is not a text input",
            Self::compose_cancel_node,
        )
    }

    /// 按 Node ID 取消组合；取消不写模型，因此组合期间被禁用的输入仍可取消。
    pub fn compose_cancel_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            // 取消组合是模态提示下的清理动作，不写入模型；挂起的父窗口也必须允许。
            let element = with_state(|state| state.element_for_node_with(node, true))?;
            with_state(|state| {
                state.require_text_input(node, element, NodeOperation::CompositionCancel)?;
                state.require_composing_text_input(node, element, NodeOperation::CompositionCancel)
            })?;
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let _phase = self.enter_event_phase();
            if let Err(error) = self.cancel_composition(node, element) {
                with_state(|state| state.phase = Phase::Idle);
                return Err(error);
            }
            let mut report = TurnReport::default();
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// `abandoned` 表示处理器 panic 已经放弃这次派发。
    pub(super) fn commit_composition(
        &mut self,
        node: NodeId,
        element: usize,
        text: &str,
    ) -> Result<(Option<TextSnapshot>, TurnReport, bool), DispatchError> {
        // 组合期间外部 value 可能已更新；候选插入编辑器当前文本并按长度夹取组合区间。
        let current_text = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCommit,
                });
            };
            Ok::<_, DispatchError>(editor.value.clone())
        })?;
        let (before, new_text, caret) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCommit,
                });
            };
            let Some(composition) = editor.composition.take() else {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::CompositionCommit,
                    reason: "text input is not composing",
                });
            };
            // 撤销回到组合开始前的已提交状态，而不是临时的 preedit caret。
            let before = TextSnapshot {
                value: current_text.clone(),
                caret: composition.base_caret,
                anchor: composition.base_anchor,
                selection: composition.base_selection,
            };
            let (start, end) = composition.base_range();
            let (new_text, next_caret) = text_edit::replace_range(&current_text, start, end, text);
            editor.caret = next_caret;
            editor.anchor = next_caret;
            editor.selection = None;
            Ok::<_, DispatchError>((before, new_text, next_caret))
        })?;
        with_state(|state| state.dispatch_text_edit(element, &new_text));
        let mut report = TurnReport::default();
        // 派发在组合结束与 `on:input` 处理器运行期间仍待结算。handler panic
        // 与 `apply_text_edit` 一样放弃这次派发，编辑器由收尾刷新带回最后
        // 已提交值；handler 返回普通 `Err` 只停止后续阶段，不放弃派发。
        // 放弃只作用于当前派发：投递滞后不再适用于它，更早的待结算编辑
        // 保留自己的投递滞后。
        let mut abandoned = false;
        let mut end_payload =
            CompositionEvent::new(node, CompositionPhase::End, text.to_owned(), caret, None);
        let end_outcome =
            self.invoke_element_outcome(element, EventKind::CompositionEnd, |event| match event {
                Event::CompositionEnd(handler) => handler(&mut end_payload),
                _ => HandlerOutcome::Ok,
            });
        let end_panicked = end_outcome.as_ref().is_some_and(|outcome| outcome.is_err());
        let end_stopped = match end_outcome {
            Some(outcome) => record_handler_stop(outcome, &mut report),
            None => false,
        };
        report.extend_outcome(end_payload.is_consumed(), end_payload.prevents_default());
        if end_panicked {
            with_state(|state| abort_text_dispatch_if_current(state, node, element));
            abandoned = true;
        }
        if end_stopped {
            return Ok((Some(before), report, abandoned));
        }
        if let Some((event_id, event)) =
            with_state(|state| state.take_element_event(element, EventKind::Input))
        {
            let mut input = InputEvent::new(EventSource::Keyboard, node, new_text.clone());
            let outcome = invoke_input_event(event_id, event, &mut input);
            let panicked = outcome.is_err();
            // 这是组合提交的最后一个处理器；停止标志不再影响后续阶段。
            record_handler_stop(outcome, &mut report);
            report.extend_outcome(input.is_consumed(), input.prevents_default());
            if panicked {
                with_state(|state| abort_text_dispatch_if_current(state, node, element));
                abandoned = true;
            }
        }
        Ok((Some(before), report, abandoned))
    }

    pub(super) fn cancel_composition(
        &mut self,
        node: NodeId,
        element: usize,
    ) -> Result<(), DispatchError> {
        let (discarded, caret, selection) = with_state(|state| {
            let LocalState::TextInput(editor) = state.element_local_mut(element) else {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::CompositionCancel,
                });
            };
            let Some(composition) = editor.composition.take() else {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::CompositionCancel,
                    reason: "text input is not composing",
                });
            };
            editor.caret = composition.base_caret;
            editor.anchor = composition.base_anchor;
            editor.selection = composition.base_selection;
            Ok((composition.preedit, editor.caret, editor.selection))
        })?;
        with_state(|state| state.mark_element_changed(element));
        let mut payload = CompositionEvent::new(
            node,
            CompositionPhase::Cancel,
            discarded.clone(),
            caret,
            selection,
        );
        if let Some(outcome) = self.invoke_element_outcome(
            element,
            EventKind::CompositionCancel,
            |event| match event {
                Event::CompositionCancel(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            },
        ) {
            self.record_pending_handler(outcome);
        }
        Ok(())
    }

    pub fn change(&mut self, label: &str, value: bool) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "change target not found",
            "change target not found",
            move |runtime, node| runtime.change_node(node, value),
        )
    }

    /// 按 Node ID 派发一次复选框 change。
    ///
    /// `on:change` 先运行，本地值只在 handler 未 panic 后应用；受控 checkbox
    /// 在 flush 后按 `checked` 绑定对齐，非受控的本地值由呈现层继续报告。
    /// 自身或祖先禁用时整次派发为空操作。
    pub fn change_node(&mut self, node: NodeId, value: bool) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.change_node_inner(node, value, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    /// 直接 change 的内部实现；click 默认在 Event 阶段复用，不再做重入门禁。
    ///
    /// 返回值附带本次 change 是否已经运行 turn 收尾（刷新）：禁用的目标
    /// 提前返回、没有刷新；其余路径恰好收尾一次。外层 click/keydown 默认
    /// 据此跳过自己的收尾。
    pub(super) fn change_node_inner(
        &mut self,
        node: NodeId,
        value: bool,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧（例如同一棵树里
            // 未绑定输入的文本编辑）；派发前的本地帧不是宿主看到的上一次
            // 提交，changed/reveal 都与 turn 开始时的已提交影子比较。
            let frames = CommittedFrameBaseline::capture();
            if with_state(|state| {
                !matches!(state.element_local(element), LocalState::Checkbox { .. })
            }) {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Change,
                });
            }
            let event = with_state(|state| state.take_element_event(element, EventKind::Change));
            let mut change = ChangeEvent::new(source, node, value);
            let mut report = TurnReport::default();
            let mut writes_before = None;
            if let Some((event_id, event)) = event {
                // 事件槽与 Event 阶段必须在 handler panic 时也恢复；guard
                // 只覆盖处理器调用，本地默认仍在回到 Idle 后按原顺序应用。
                let outcome = {
                    let _phase = self.enter_event_phase();
                    // 处理器的可见写入与本地默认都会推进 revision：受控控件的
                    // 本地切换即使被绑定重新对齐，`update_local` 也已把树标脏。
                    // 在派发前取一次写入证据，收尾 flush 之后才能把“handler 写
                    // 了可见状态”从“本地默认对齐”里分出来；memo 链的后续跳在
                    // flush 里重算，只在 handler 返回时比较会漏掉它们。
                    writes_before = Some(with_state(State::write_witness));
                    invoke_change_event(event_id, event, &mut change)
                };
                let stop = record_handler_stop(outcome, &mut report) || self.turn_budget_exceeded();
                with_state(|state| state.phase = Phase::Idle);
                if !stop && !change.is_consumed() && !change.prevents_default() {
                    with_state(|state| state.update_local(element, LocalUpdate::Change(value)));
                }
            } else if !change.is_consumed()
                && !change.prevents_default()
                && !self.turn_budget_exceeded()
            {
                with_state(|state| state.update_local(element, LocalUpdate::Change(value)));
            }
            report.set_outcome(change.is_consumed(), change.prevents_default());
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote =
                writes_before.is_some_and(|before| with_state(State::write_witness) != before);
            // 已提交影子是唯一的变化证据：本地默认切换被受控绑定重新对齐
            // 时已提交呈现没有变化；处理器的可见写入即使没有消费事件、默认
            // 切换也被对齐回去，仍然是呈现变化。收尾在同一 flush 里发布
            // 的保留帧（包括别的树里的延迟模型写入）同样是呈现变化，即使
            // 它不在被切换的复选元素上。reveal 只取已提交帧。
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    pub fn submit(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "submit target not found",
            "submit target not found",
            Self::submit_node,
        )
    }

    /// 按 Node ID 派发一次 submit；handler 的 `Err`/panic 进入 turn 报告。
    pub fn submit_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.submit_node_inner(node, EventSource::Accessibility)
            .map(|(report, _)| report)
    }

    /// 直接 submit 的内部实现；click/keydown 默认在 Event 阶段复用。
    ///
    /// 返回值附带本次 submit 是否已经运行 turn 收尾（刷新）：禁用的目标
    /// 提前返回、没有刷新；其余路径恰好收尾一次。外层 click/keydown 默认
    /// 据此跳过自己的收尾。
    pub(super) fn submit_node_inner(
        &mut self,
        node: NodeId,
        source: EventSource,
    ) -> Result<(TurnReport, bool), DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok((TurnReport::default(), false));
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            // 处理器写入仍是等值提交的呈现变化证据。
            let frames = CommittedFrameBaseline::capture();
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::Submit, NodeOperation::Submit)?;
            let mut submit_event = SubmitEvent::new(node, source);
            let writes_before = with_state(State::write_witness);
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::Submit(handler) => handler(&mut submit_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            with_state(|state| state.phase = Phase::Idle);
            let committed = self.finish_turn_committed(&mut report);
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (committed && handler_wrote) {
                report.mark_changed();
            }
            report.extend_outcome(submit_event.is_consumed(), submit_event.is_prevented());
            report.merge_reveal(diff.reveal);
            Ok((report, true))
        })
    }

    /// 组合中的候选 Enter 与取消 Escape 在用户 key handler 之前被消费；
    /// 候选文本由 IME 随后通过 compositionend/`compose_commit` 确认。
    /// 其他键仍按普通路由派发。未消费的 Enter 才是表单提交命令。
    pub fn keydown(&mut self, label: &str, key: Key) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "keydown target not found",
            "keydown target not found",
            move |runtime, node| runtime.keydown_node(node, key),
        )
    }

    /// 按 Node ID 派发 keydown；组合中的 Enter/Escape 仍然优先被编辑器消费。
    /// 已解析目标的直接 keydown：只运行节点自己的普通 handler，不回溯祖先。
    pub fn keydown_node(&mut self, node: NodeId, key: Key) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        self.keydown_node_inner(node, key)
    }

    /// keydown 的本地处理；路由默认与排队 Intent 在 turn 内复用。
    pub(super) fn keydown_node_inner(
        &mut self,
        node: NodeId,
        key: Key,
    ) -> Result<TurnReport, DispatchError> {
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            if with_state(|state| state.element_effectively_disabled(element)) {
                return Ok(TurnReport::default());
            }
            let tree = with_state(|state| state.tree_for_element(element));
            // 收尾 flush 可能发布早先失败 turn 保留的帧；turn 开始时的已提交
            // 影子才是宿主看到的上一次提交，也是 changed/reveal 的基线。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            if with_state(|state| state.element_local(element).is_composing()) {
                let mut report = TurnReport::default();
                if key == Key::Escape {
                    let _phase = self.enter_event_phase();
                    if let Err(error) = self.cancel_composition(node, element) {
                        with_state(|state| state.phase = Phase::Idle);
                        return Err(error);
                    }
                }
                report.set_outcome(true, false);
                with_state(|state| state.phase = Phase::Idle);
                let any_committed = self.finish_turn_committed(&mut report);
                // 取消组合的本地 preedit 移除只有在收尾提交后才进入呈现；
                // 取消 handler 留下刷新前故障时没有新帧，不能请求显露。
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(tree);
                if diff.moved || (any_committed && handler_wrote) {
                    report.mark_changed();
                }
                report.merge_reveal(diff.reveal);
                return Ok(report);
            }
            let (event_id, event) =
                self.take_node_event(node, element, EventKind::KeyDown, NodeOperation::KeyDown)?;
            // 直接原语的路由节点就是 handler 的 target；它与路由 keydown
            // 的节点目标一致，不能沿用 `KeyEvent::new` 的 App 初始目标。
            let mut key_event = KeyEvent::with_details(
                key,
                Code::Other(0),
                Modifiers::new(false, false, false, false),
                false,
                EventTarget::Node(node),
            );
            let outcome = invoke_event(event_id, event, |event| match event {
                Event::KeyDown(handler) => handler(&mut key_event),
                _ => HandlerOutcome::Ok,
            });
            let mut report = TurnReport::default();
            match outcome {
                Ok(HandlerOutcome::Ok) => {}
                Ok(HandlerOutcome::Err(error)) => {
                    report.push_error(TurnError::HandlerFailed(error));
                }
                Err(panic) => report.push_error(TurnError::HandlerPanicked(panic)),
            }
            report.set_outcome(
                key_event.is_consumed()
                    || report
                        .errors()
                        .iter()
                        .any(|error| matches!(error, TurnError::HandlerPanicked(_))),
                key_event.prevents_default(),
            );
            with_state(|state| state.phase = Phase::Idle);
            let any_committed = self.finish_turn_committed(&mut report);
            // 直接 keydown 与路由 keydown 相同：变化与显露都只取已提交
            // 影子；刷新之前失败的收尾没有新帧。空 handler 与恢复的相同
            // 帧不推进已提交呈现，保持沉默；同一收尾发布的保留帧是呈现
            // 变化，即使它在被路由元素之外。
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since(tree);
            if diff.moved || (any_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// headless 焦点命令：先对旧目标派发一次 blur，再对新目标派发一次 focus。
    ///
    /// blur/focus 处理器与焦点移动收尾 flush 的失败进入返回的报告；只有调用
    /// 约定错误（查找失败、目标不可聚焦、重入）返回 [`MountError`]。
    pub fn focus(&mut self, label: &str) -> Result<TurnReport, MountError> {
        self.dispatch_label(
            FindTarget::Label(label.to_owned()),
            "focus target not found",
            "focus target is not focusable",
            Self::focus_node,
        )
    }

    /// 按 Node ID 移动焦点；不可聚焦的目标返回 `WrongKind`，焦点保持不变。
    ///
    /// 焦点移动收尾 flush 的失败（factory、绑定、焦点结算）进入返回的报告，
    /// 不再变成 [`DispatchError::Command`]。
    pub fn focus_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            if !with_state(|state| state.is_focusable(element)) {
                return Err(DispatchError::WrongKind {
                    node,
                    operation: NodeOperation::Focus,
                });
            }
            // 焦点移动前的已提交影子：变化的唯一比较基线。刷新已经运行并
            // 失败时 `refresh_tree_once` 仍提交了焦点所在的树，提交之后才
            // 报错也算这次提交；刷新之前的失败（settle/fault）没有新快照。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, Some(element));
            let mut report = TurnReport::default();
            // 焦点移动的收尾 flush 失败属于本 turn：handler 已经运行；失败的
            // 刷新仍可能先提交焦点所在的树、再报错。错误留在报告里，不升级
            // 成 `DispatchError::Command` 结束宿主会话。
            let result = self.move_focus(tree, Some(element));
            self.finish_focus_turn(&mut report, result, baseline);
            // 目标已经是焦点时 move_focus 不派发 handler、不移动焦点，但收尾
            // flush 仍可能发布早先失败 turn 保留的帧。changed 取已提交影子
            // 的差异：焦点真的换了，或这次 flush 提交了任何与 turn 开始不同
            // 的已发布呈现。等值对齐（已提交呈现没有变化）保持静默；
            // Stalled 的补发刷新与提交后报错的刷新都由同一份影子覆盖。
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 按 Node ID 清除焦点：只有该元素仍是当前焦点时才清空，绝不改焦到其他元素。
    ///
    /// 已提交但未持有焦点的元素返回 `Rejected`；迟到的原生 blur 不会命中新的焦点。
    /// blur 处理器与收尾 flush 的失败进入返回的报告，而不是入口错误。
    pub fn blur_node(&mut self, node: NodeId) -> Result<TurnReport, DispatchError> {
        let _turn = self.begin_direct_turn()?;
        let state = self.state.clone();
        context::install(&state, || {
            let element = with_state(|state| state.element_for_node(node))?;
            let tree = with_state(|state| state.tree_for_element(element))
                .ok_or(DispatchError::StaleNode(node))?;
            let focused = with_state(|state| state.focused_in(tree));
            if focused != Some(element) {
                return Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::Blur,
                    reason: "node is not focused",
                });
            }
            // 与 `focus_node` 相同：变化与显露都只取焦点移动前后的已提交
            // 影子；提交之后才报错的收尾同样已经发布了焦点。没有移动焦点
            // 的 blur 也可能由收尾 flush 提交早先失败 turn 保留的帧。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let mut report = TurnReport::default();
            // blur 的 handler 与收尾 flush 失败都进入报告；入口不再把它们
            // 变成命令派发错误。
            let result = self.move_focus(tree, None);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 清空焦点窗口的焦点；没有当前目标时不派发事件。
    ///
    /// blur 处理器与收尾 flush 的失败进入返回的报告；只有调用约定错误返回
    /// [`MountError`]。
    pub fn blur(&mut self) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let state = self.state.clone();
        context::install(&state, || {
            let mut report = TurnReport::default();
            let Some(tree) = with_state(|state| state.active_tree_key()) else {
                return Ok(report);
            };
            // 与 `focus_node` 相同：提交之后才报错的刷新同样发布了焦点，
            // 变化与显露都只取已提交影子；没有焦点时收尾 flush 提交的保留
            // 帧同样是呈现变化。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let result = self.move_focus(tree, None);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// Tab / 方向键的向前遍历；到末尾后回到第一个可聚焦控件。
    pub fn focus_next(&mut self) -> Result<TurnReport, MountError> {
        self.traverse_focus(true)
    }

    /// Tab / 方向键的向后遍历；到开头后回到最后一个可聚焦控件。
    pub fn focus_previous(&mut self) -> Result<TurnReport, MountError> {
        self.traverse_focus(false)
    }

    /// 在指定窗口内向前遍历焦点；焦点不会越过窗口边界。
    ///
    /// 窗口没有可聚焦控件时什么也不做；原生输入不应因为一个空窗口而报错。
    pub fn focus_next_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in(window, true)
    }

    /// 在指定窗口内向后遍历焦点；焦点不会越过窗口边界。
    ///
    /// 窗口没有可聚焦控件时什么也不做。
    pub fn focus_previous_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in(window, false)
    }

    /// 只清除指定窗口的焦点；其他窗口的焦点保持不变。
    ///
    /// blur 处理器与 flush/刷新产生的错误都进入返回的 [`TurnReport::errors`]，
    /// 宿主按可恢复诊断处理；只有调用约定失败（重入、其他 Runtime、已关闭的
    /// 窗口）返回 [`WindowError`]。
    pub fn blur_in(&mut self, window: WindowCtx) -> Result<TurnReport, WindowError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| WindowError::State(REENTRANT_TURN))?;
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = TreeSlot::Window(window.key);
            // 与 `blur` 相同：revision 已经提交的失败刷新仍然发布了焦点，
            // 变化与显露都只取已提交影子；没有焦点时收尾 flush 提交的保留
            // 帧同样是呈现变化。
            let frames = CommittedFrameBaseline::capture();
            let baseline = self.focus_baseline(tree, None);
            let mut report = TurnReport::default();
            // fire_blur 暂存的 HandlerFailed/HandlerPanicked 与收尾失败都进入
            // 同一报告；失败的阶段决定 `finish_focus_turn` 是否补一次刷新。
            let result = self.move_focus(tree, None);
            self.finish_focus_turn(&mut report, result, baseline);
            let diff = frames.diff_since(Some(tree));
            if diff.moved {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    pub(super) fn traverse_focus(&mut self, forward: bool) -> Result<TurnReport, MountError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| MountError::Component(REENTRANT_TURN))?;
        let state = self.state.clone();
        context::install(&state, || {
            let tree = with_state(|state| state.active_tree_key())
                .ok_or(MountError::Component("no focusable target"))?;
            self.traverse_focus_for(tree, forward)
        })
    }

    pub(super) fn traverse_focus_in(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<TurnReport, WindowError> {
        let _turn = self
            .begin_direct_turn()
            .map_err(|_| WindowError::State(REENTRANT_TURN))?;
        self.traverse_focus_in_inner(window, forward)
    }

    /// Tab 默认在 Event 阶段复用；重入门禁由外层原语负责。
    pub(super) fn traverse_focus_in_inner(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<TurnReport, WindowError> {
        self.traverse_focus_in_inner_with_flush(window, forward)
            .map(|(report, _)| report)
    }

    /// 与 [`Self::traverse_focus_in_inner`] 相同，并报告焦点移动是否已经
    /// 结束本 turn 的收尾（`finish_focus_turn` 运行了刷新）。
    ///
    /// Tab 默认据此跳过 `route_keydown` 的最终 `finish_turn`：无论收尾成功
    /// 还是失败，刷新已经恰好运行一次；失败的 Show/For 仍带 dirty 标记，
    /// 再收尾只会重跑用户 factory 并把同一个 factory 错误重复记入报告。
    pub(super) fn traverse_focus_in_inner_with_flush(
        &mut self,
        window: WindowCtx,
        forward: bool,
    ) -> Result<(TurnReport, bool), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            let tree = TreeSlot::Window(window.key);
            if with_state(|state| state.focus_order(tree)).is_empty() {
                // 没有可聚焦控件：默认没有派发焦点事件，也没有运行收尾。
                return Ok((TurnReport::default(), false));
            }
            self.traverse_focus_for_with_flush(tree, forward)
                .map_err(WindowError::Mount)
        })
    }

    pub(super) fn traverse_focus_for(
        &mut self,
        tree: TreeSlot,
        forward: bool,
    ) -> Result<TurnReport, MountError> {
        self.traverse_focus_for_with_flush(tree, forward)
            .map(|(report, _)| report)
    }

    /// 依次聚焦下一个目标并结束 turn；返回值同时报告这次收尾是否运行
    /// （移动焦点总是运行 `finish_focus_turn`）。
    pub(super) fn traverse_focus_for_with_flush(
        &mut self,
        tree: TreeSlot,
        forward: bool,
    ) -> Result<(TurnReport, bool), MountError> {
        let order = with_state(|state| state.focus_order(tree));
        if order.is_empty() {
            return Err(MountError::Component("no focusable target"));
        }
        let current = with_state(|state| state.focused_in(tree))
            .and_then(|focused| order.iter().position(|id| *id == focused));
        let index = match (forward, current) {
            (true, Some(index)) => (index + 1) % order.len(),
            (true, None) => 0,
            (false, Some(0)) => order.len() - 1,
            (false, Some(index)) => index - 1,
            (false, None) => order.len() - 1,
        };
        // 与 `focus_node` 相同：失败刷新在 `refresh_tree_once` 里提交的
        // 焦点仍进入已提交快照；刷新之前的失败没有新帧，不请求显露。
        // 变化与显露都只取焦点移动前后的已提交影子。
        let frames = CommittedFrameBaseline::capture();
        let baseline = self.focus_baseline(tree, Some(order[index]));
        let mut report = TurnReport::default();
        // Tab/方向键的焦点移动同样把收尾失败留在报告里；宿主键盘入口
        // 只把报告错误转成诊断，不再当成 target 失效吞掉。
        let result = self.move_focus(tree, Some(order[index]));
        self.finish_focus_turn(&mut report, result, baseline);
        let diff = frames.diff_since(Some(tree));
        // changed 取已提交影子的差异：焦点真的换了，或收尾 flush 发布了
        // 早先失败 turn 保留的帧。只有一个可聚焦控件时目标就是当前焦点，
        // 本身不移动焦点，但等值提交必须保持静默；Stalled 的补发刷新成功
        // 时同样由这次提交置位。
        if diff.moved {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        Ok((report, true))
    }

    pub(super) fn move_focus(
        &mut self,
        tree: TreeSlot,
        target: Option<usize>,
    ) -> Result<(), FocusFlushError> {
        if let TreeSlot::Window(key) = tree {
            with_state(|state| state.focused_window = Some(key));
        }
        let current = with_state(|state| state.focused_in(tree));
        if current == target {
            return Ok(());
        }
        with_state(|state| {
            state.phase = Phase::Event;
            state.fault = None;
            state.write_error = None;
        });
        let mut panicked = false;
        if let Some(old) = current {
            with_state(|state| state.set_focused_in(tree, None));
            if with_state(|state| state.element_is_mounted(old)) {
                panicked = self.fire_blur(old, FocusCause::Command);
            }
        }
        if let Some(target) = target {
            with_state(|state| state.set_focused_in(tree, Some(target)));
            if !panicked {
                self.fire_focus(target, FocusCause::Command);
            }
        }
        with_state(|state| state.phase = Phase::Idle);
        // 与 `finish_command` 相同的两段，但保留失败发生在刷新之前还是之后：
        // 调用方据此决定是否需要补一次收尾 flush。
        if let Err(error) = self.finish_command_without_ui() {
            return Err(FocusFlushError::Stalled(error));
        }
        self.refresh_internal().map_err(FocusFlushError::Refreshed)
    }

    /// 运行 blur 处理器；`Err`/panic 暂存进当前 turn，返回是否 panic。
    ///
    /// 焦点结算发生在 flush 内，没有独立报告可写，因此结果由外层 turn 的
    /// `finish_turn*` 统一并入 `TurnReport.errors`。
    pub(super) fn fire_blur(&mut self, element: usize, cause: FocusCause) -> bool {
        let Some((id, mut event)) =
            with_state(|state| state.take_element_event(element, EventKind::Blur))
        else {
            return false;
        };
        let node = with_state(|state| state.elements[element].id);
        let mut payload = BlurEvent::new(node, cause);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| match &mut event {
                Event::Blur(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            })
        };
        with_state(|state| state.put_event(id, event));
        self.record_pending_handler(outcome)
    }

    pub(super) fn fire_focus(&mut self, element: usize, cause: FocusCause) -> bool {
        let Some((id, mut event)) =
            with_state(|state| state.take_element_event(element, EventKind::Focus))
        else {
            return false;
        };
        let node = with_state(|state| state.elements[element].id);
        let mut payload = FocusEvent::new(node, cause);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| match &mut event {
                Event::Focus(handler) => handler(&mut payload),
                _ => HandlerOutcome::Ok,
            })
        };
        with_state(|state| state.put_event(id, event));
        self.record_pending_handler(outcome)
    }

    /// 取事件槽、运行 handler、无条件放回；handler 结果与 panic 一起返回。
    ///
    /// 预算耗尽时跳过 handler，由 turn 收尾报告 `BudgetExceeded`。
    pub(super) fn invoke_element_outcome(
        &mut self,
        element: usize,
        kind: EventKind,
        invoke: impl FnOnce(&mut Event) -> HandlerOutcome,
    ) -> Option<Result<HandlerOutcome, PanicInfo>> {
        let (id, mut event) = with_state(|state| state.take_element_event(element, kind))?;
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            catch_panic(|| invoke(&mut event))
        };
        with_state(|state| state.put_event(id, event));
        Some(outcome)
    }

    /// 进入 Event 阶段；返回的 guard 在退出（含提前返回与 unwind）时恢复
    /// 进入前的阶段。
    ///
    /// 事件入口在进入阶段后仍可能因内建默认被拒绝而提前返回（例如没有
    /// `on:input` 的文本输入上的 Backspace/Delete）。阶段必须与事件槽一起
    /// 恢复，否则后续直接原语会一直看到 [`DispatchError::Reentrant`]，排队
    /// Intent 也永远等不到 Idle。正常路径仍在 flush 前显式回到 Idle，guard
    /// 只兜住没有走到收尾的出口。
    #[must_use = "the guard restores the previous phase on drop"]
    pub(super) fn enter_event_phase(&self) -> PhaseGuard {
        let guard = PhaseGuard::enter(Phase::Event);
        with_state(|state| {
            state.fault = None;
            state.write_error = None;
        });
        guard
    }

    /// 直接原语入口：turn 内重入返回 [`DispatchError::Reentrant`]，Idle 入口
    /// 清零本 turn 的预算计数。条目错误在 turn 内由 `finish_turn*` 汇总。
    ///
    /// 返回的 [`TurnScopeGuard`] 必须活到入口函数结束：没有 `finish_turn*`
    /// 的提前返回由它结束 turn 归属，下一次公开刷新不会再看到残留的
    /// `turn.active`。
    pub(super) fn begin_direct_turn(&self) -> Result<TurnScopeGuard, DispatchError> {
        {
            let mut state = self.state.borrow_mut();
            if matches!(
                state.phase,
                Phase::Event | Phase::Delivery | Phase::Binding | Phase::Memo
            ) {
                return Err(DispatchError::Reentrant);
            }
            state.begin_turn();
        }
        Ok(TurnScopeGuard::adopt(Rc::clone(&self.state)))
    }

    /// 为一次处理器调用计数；超过 `TurnBudget::DEFAULT.handlers` 时返回 true，
    /// 调用方停止本事件的后续处理器与默认动作。
    pub(super) fn charge_handler(&self) -> bool {
        charge_handler_slot()
    }

    /// 暂存没有报告可写的处理器结果；返回是否发生 panic。
    pub(super) fn record_pending_handler(
        &self,
        outcome: Result<HandlerOutcome, PanicInfo>,
    ) -> bool {
        with_state(|state| {
            let epoch = state.current_turn_epoch();
            match outcome {
                Ok(HandlerOutcome::Ok) => false,
                Ok(HandlerOutcome::Err(error)) => {
                    state.turn.pending_errors.push(PendingError {
                        epoch,
                        result: PendingResult::HandlerFailed(error),
                    });
                    false
                }
                Err(panic) => {
                    state.turn.pending_errors.push(PendingError {
                        epoch,
                        result: PendingResult::HandlerPanicked(panic),
                    });
                    true
                }
            }
        })
    }

    /// 本 turn 的处理器或请求预算是否已耗尽。
    pub(super) fn turn_budget_exceeded(&self) -> bool {
        with_state(|state| state.turn.budget_exceeded)
    }

    /// 把本 turn 暂存的处理器错误、读失败、cleanup panic、其余树的 flush
    /// 错误与预算超限并入报告，并结束这个 turn 的错误归属。
    pub(super) fn drain_turn_state(&self, report: &mut TurnReport) {
        self.drain_turn_state_inner(report, None);
    }

    /// 只收走属于 `epoch` 的 pending 处理器错误。
    ///
    /// 关闭 panic turn 在公开入口之外运行：没有归属的记录（例如公开
    /// `refresh` 为下一次普通 turn 暂存的 handler 错误）不能被关闭错误
    /// 认领。其余 turn 级记录（field fault、cleanup panic、多树失败、
    /// 预算）仍按本 turn 取走。
    pub(super) fn drain_turn_state_for_epoch(&self, report: &mut TurnReport, epoch: u64) {
        self.drain_turn_state_inner(report, Some(epoch));
    }

    pub(super) fn drain_turn_state_inner(&self, report: &mut TurnReport, only_epoch: Option<u64>) {
        let (mut errors, exceeded, field, cleanup, extra, structure_write) = with_state(|state| {
            let pending = std::mem::take(&mut state.turn.pending_errors);
            let errors: Vec<TurnError> = match only_epoch {
                Some(epoch) => {
                    let (mine, others): (Vec<_>, Vec<_>) = pending
                        .into_iter()
                        .partition(|pending| pending.epoch == epoch);
                    state.turn.pending_errors = others;
                    mine.into_iter()
                        .map(PendingError::into_turn_error)
                        .collect()
                }
                None => pending
                    .into_iter()
                    .map(PendingError::into_turn_error)
                    .collect(),
            };
            let exceeded = std::mem::take(&mut state.turn.budget_exceeded);
            let field = std::mem::take(&mut state.turn.field_faults);
            let cleanup = std::mem::take(&mut state.turn.cleanup_panics);
            let extra = std::mem::take(&mut state.turn.extra_flush_errors);
            // 没有被任何 staging 检查消费的写入标记仍属于本 turn；
            // 在结束归属前报告，不能留给下一次无关 turn。
            let structure_write = state.take_structure_write();
            state.turn.active = false;
            (errors, exceeded, field, cleanup, extra, structure_write)
        });
        errors.extend(structure_write.into_iter().map(turn_error_from_mount));
        errors.extend(field.into_iter().map(TurnError::FieldFault));
        errors.extend(cleanup.into_iter().map(TurnError::CleanupPanicked));
        errors.extend(extra.into_iter().map(turn_error_from_mount));
        report.errors.extend(errors);
        if exceeded {
            report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
        }
    }

    /// 取走结构 turn 的 flush 级 fault 集合，并把缺的项并入该 turn 报告。
    ///
    /// [`State::record_read_fault`] 同时写入 `read_faults` 与
    /// `turn.field_faults`；正常路径上 [`Runtime::drain_turn_state`] 已经
    /// 覆盖全部 fault。这里按错误值去重后补入，让两条通道即使在未来分叉
    /// 也不会漏掉本 turn 的 fault；集合本身必须取走，否则连续两个结构
    /// turn 读到同一个 fault 时第二个会因去重而静默丢失。
    pub(super) fn drain_structure_turn_faults(&self, report: &mut TurnReport) {
        let faults = std::mem::take(&mut self.state.borrow_mut().read_faults);
        for fault in faults {
            let error = TurnError::FieldFault(fault);
            if !report.errors.contains(&error) {
                report.errors.push(error);
            }
        }
    }

    /// 按 FIFO 执行处理器内排队的 Intent；嵌套 turn 不再递归 drain，
    /// 保证先排队的先运行。目标在排队后失效是正常竞态，不产生错误。
    ///
    /// 队列可能包含更早被放弃的批次留下的 Intent；它们在这里与本次 turn
    /// 排队的项一起按 FIFO 执行，只有真正执行才出队。
    pub(super) fn drain_queued_intents(&mut self, report: &mut TurnReport) {
        self.drain_queued_intents_with(|nested| report.absorb(nested));
    }

    /// Delivery 批次末 drain：每个嵌套 turn 的报告转换成批次通道的错误。
    ///
    /// 批次外暂存的 pending 记录（例如公开刷新留给下一次普通 turn 的
    /// handler 错误）先移出：嵌套 turn 的 `drain_turn_state` 会收走全部
    /// pending 记录，不能让它把非批次错误带进 `DeliveryReport`。drain 结束
    /// 后原样放回，保持“批次只认领本批次 epoch”的契约。
    pub(crate) fn drain_delivery_intents(&mut self, report: &mut crate::task::DeliveryReport) {
        let foreign = with_state(|state| std::mem::take(&mut state.turn.pending_errors));
        self.drain_queued_intents_with(|nested| report.absorb_turn(nested));
        with_state(|state| {
            state.turn.pending_errors.splice(0..0, foreign);
        });
    }

    pub(super) fn drain_queued_intents_with(&mut self, mut absorb: impl FnMut(TurnReport)) {
        let already = with_state(|state| {
            let was = state.turn.draining_intents;
            state.turn.draining_intents = true;
            was
        });
        if already {
            return;
        }
        // 外层 settlement 的刷新已经失败时，嵌套 turn 不再重跑刷新：dirty
        // 的失败结构留给下一次独立 turn 重试一次。`begin_turn` 为独立 turn
        // 清零该标记，这里在每次 begin 之后恢复；某个嵌套 turn 自己失败后
        // 同一 drain 里的后续兄弟也不重试，保证一次 settlement 至多一次
        // 失败刷新。
        let mut flush_failed = with_state(|state| state.turn.flush_failed);
        while let Some(queued) = with_state(|state| state.turn.queued_intents.pop_front()) {
            // 每个排队 Intent 是外层 turn 之后独立结算的 turn：它自己的
            // 绑定 fault、cleanup panic 与多树 flush 错误必须归入它自己的
            // 报告，再由外层报告合并。`draining_intents` 保持为真，后续
            // 再排队的 Intent 仍按 FIFO 留给本轮。
            with_state(|state| {
                state.begin_turn();
                state.turn.draining_intents = true;
                state.turn.flush_failed = flush_failed;
            });
            let mut nested = match self.dispatch_intent_now(queued.intent) {
                Ok(nested) => nested,
                Err(
                    DispatchError::UnknownNode(_)
                    | DispatchError::StaleNode(_)
                    | DispatchError::Hidden(_)
                    | DispatchError::Suspended(_)
                    | DispatchError::TargetClosed,
                ) => TurnReport::default(),
                Err(error) => {
                    let mut nested = TurnReport::default();
                    nested.push_error(TurnError::HandlerFailed(HandlerError::new(format!(
                        "queued intent rejected: {error}"
                    ))));
                    nested
                }
            };
            // 提前返回的路径（目标在排队后失效等）没有经过 finish_turn；
            // 立即结算本次 Intent 的 turn 状态，避免归属到下一条 Intent。
            self.drain_turn_state(&mut nested);
            flush_failed |= with_state(|state| state.turn.flush_failed);
            absorb(nested);
        }
        with_state(|state| state.turn.draining_intents = false);
    }

    /// 回到 Idle 并收尾，报告本次收尾的错误与提交结果。
    pub(super) fn leave_event_phase_changed(&mut self) -> FinishOutcome {
        with_state(|state| state.phase = Phase::Idle);
        self.finish_command_changed()
    }

    pub(super) fn finish_command(&mut self) -> Result<(), MountError> {
        self.finish_command_without_ui()?;
        self.refresh_internal()
    }

    /// 普通收尾并报告本次收尾是否提交了新的树 revision；不直接改 `changed`。
    ///
    /// 刷新在提交 revision 之后报错时仍然算提交：已经提交的帧进入呈现，
    /// 错误只是附在同一个 turn 报告里。刷新之前的失败没有新帧。
    ///
    /// 供需要把自己的可见性判断与提交合并的入口使用：change 的本地默认
    /// 可能被受控绑定重新对齐，这类提交不改变已提交的呈现。
    pub(super) fn finish_turn_committed(&mut self, report: &mut TurnReport) -> bool {
        let committed = self.finish_command_changed().into_committed(report);
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
        committed
    }

    pub(super) fn finish_turn_plain(&mut self, report: &mut TurnReport) {
        if let Err(error) = self.finish_command() {
            report.push_error(turn_error_from_mount(error));
        }
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
    }

    /// 用一次焦点移动的收尾结果结束本 turn。
    ///
    /// - `Ok`：焦点移动自己的 flush 已经发布了树；这里只做普通收尾。
    /// - [`FocusFlushError::Stalled`]：先把刷新前取走的 fault/write 记入报告，
    ///   再补上尚未运行的那次刷新；补发的刷新成功提交 revision 才算发布。
    /// - [`FocusFlushError::Refreshed`] 的 flush 已经失败并结束了本轮刷新；
    ///   失败的 Show/For 仍带 dirty 标记，再 flush 只会重跑用户 factory 并把
    ///   同一个错误重复记入报告。这里只结算本 turn 暂存的处理器错误、其余树
    ///   的失败与排队 Intent，保证公开入口返回 `Ok(TurnReport)` 时错误已经
    ///   就位，宿主按可恢复诊断处理。
    ///
    /// 调用方不能从这个结果推断“有没有新帧”：失败的刷新同样可能先在
    /// [`Self::refresh_tree_once`] 里提交 revision、后报错。`changed` 与
    /// `reveal` 按调用方在移动前后取到的已提交影子
    /// （[`CommittedFrameBaseline`]）判定，不只看焦点身份：收尾 flush 发布
    /// 早先失败 turn 保留的帧同样是呈现变化。
    ///
    /// 失败刷新写回 `State` 的次要 typed 失败不再留给下一次无关 turn：本
    /// turn 是它们的归属，在这里并入报告（见
    /// [`Self::report_residual_flush_errors`]）。
    ///
    /// 收尾完成后用 `baseline` 检查这次移动是否真的提交：没有提交的焦点
    /// 移动只存在于本地状态，必须回到移动前（见
    /// [`Self::restore_unpublished_focus`]）。
    pub(super) fn finish_focus_turn(
        &mut self,
        report: &mut TurnReport,
        result: Result<(), FocusFlushError>,
        baseline: FocusBaseline,
    ) {
        match result {
            Ok(()) => {
                self.finish_focus_turn_plain(report);
            }
            Err(FocusFlushError::Stalled(error)) => {
                report.push_error(turn_error_from_mount(error));
                self.finish_focus_turn_plain(report);
            }
            Err(FocusFlushError::Refreshed(error)) => {
                report.push_error(turn_error_from_mount(error));
                self.report_residual_flush_errors(report);
                self.drain_turn_state(report);
                self.drain_queued_intents(report);
            }
        }
        self.restore_unpublished_focus(baseline);
    }

    /// 在焦点移动之前取基线；与 [`Self::restore_unpublished_focus`] 配对。
    pub(super) fn focus_baseline(&self, tree: TreeSlot, target: Option<usize>) -> FocusBaseline {
        let focused = with_state(|state| state.focused_in(tree));
        FocusBaseline {
            tree,
            focused,
            window: with_state(|state| state.focused_window),
            revision: self.tree_revision(tree),
            moved: focused != target,
            dirty: with_state(|state| state.tree_dirty_baseline_for(tree)),
        }
    }

    /// 收尾没有提交这棵树的新 revision 时，把本地焦点恢复到移动前。
    ///
    /// 失败的刷新不会发布焦点：本地焦点若留在目标上，下一次焦点命令会
    /// early-return，之后才提交的那一帧既没有 `changed` 也没有 `reveal`。
    /// `Stalled` 之后补发的刷新、以及“先提交后报错”的刷新都推进 revision，
    /// 属于已发布，不在这里回滚。未改变树内焦点的命令（目标已经是当前
    /// 焦点）只切换活动窗口，不提交 revision，也不回滚窗口激活。恢复只改
    /// 本地状态并标脏，不派发焦点事件。
    pub(super) fn restore_unpublished_focus(&mut self, baseline: FocusBaseline) {
        if !baseline.moved || self.tree_revision(baseline.tree) != baseline.revision {
            return;
        }
        with_state(|state| {
            state.set_focused_in(baseline.tree, baseline.focused);
            state.focused_window = baseline.window;
            // set_focused_in 会重新标脏；本地焦点已经回到已提交帧，树级
            // 标记也回到移动之前，下一次普通收尾不会再提交这棵等值的树。
            state.restore_tree_dirty(baseline.dirty);
        });
    }

    /// 组合终态收尾没有提交时恢复派发前的值/caret/preedit。
    ///
    /// 与 [`Self::restore_unpublished_focus`] 相同：未发布的本地帧不能成为
    /// 下一次 turn 的基线，否则 preedit 移除会在之后某个提交里悄悄发布而
    /// 不报告 `composition_changed`。
    pub(super) fn restore_unpublished_composition(
        &mut self,
        node: NodeId,
        element: usize,
        baseline: Option<&CompositionBaseline>,
    ) {
        if let Some(baseline) = baseline {
            with_state(|state| restore_composition_baseline(state, node, element, baseline));
        }
    }

    /// 失败刷新之后的普通收尾：`finish_command`、错误并入报告、结束 turn
    /// 归属与排队 Intent。
    ///
    /// 与 [`Self::finish_turn_plain`] 的差别只在错误路径：刷新失败时先把
    /// 写回 `State` 的次要 typed 失败并进同一报告，再结束 turn。这里不返回
    /// 提交结果：调用方（焦点/blur/遍历入口）用移动前后的已提交影子判定
    /// changed，提交后才报错的刷新也算提交，收尾 flush 发布的保留帧同样
    /// 计入。
    pub(super) fn finish_focus_turn_plain(&mut self, report: &mut TurnReport) {
        let finish = self.finish_command_changed();
        if let Some(error) = finish.error {
            report.push_error(turn_error_from_mount(error));
            self.report_residual_flush_errors(report);
        }
        self.drain_turn_state(report);
        self.drain_queued_intents(report);
    }

    /// 把失败刷新写回 `State` 的次要 typed 失败并入本 turn 报告。
    ///
    /// 普通收尾在刷新之前运行 `finish_command_without_ui`，会取走这些通道；
    /// 刷新已经失败的路径跳过了那一步，若不在这里取走，`fault` 与
    /// `write_error` 会留给下一次无关 turn。关闭 panic 的收尾同样复用本
    /// 路径：入口错误的优先级只允许一条旁路随 `finish.error` 交付，其余
    /// 必须折叠进同一个关闭报告。与收尾相同的优先级：Context 先于 Write；
    /// 创建拒绝由 `finish_command_without_ui` 转成 pending 记录，随后由
    /// `drain_turn_state` 并入报告。
    pub(super) fn report_residual_flush_errors(&mut self, report: &mut TurnReport) {
        while let Err(error) = self.finish_command_without_ui() {
            report.push_error(turn_error_from_mount(error));
        }
    }

    /// 收尾并报告本次 flush 的错误与是否推进了任一树的 revision。
    ///
    /// `changed` 必须来自实际提交，而不是命令类型：空 click、无移动的 Tab
    /// 与无写入的 submit 都不能让宿主做第二次场景构建。刷新可能在提交
    /// revision 之后才返回错误（失败的工厂不撤销该帧），所以提交结果不能
    /// 从 `Result` 推导；刷新之前的失败没有提交，`committed` 为假。
    pub(super) fn finish_command_changed(&mut self) -> FinishOutcome {
        if let Err(error) = self.finish_command_without_ui() {
            return FinishOutcome {
                error: Some(error),
                committed: false,
            };
        }
        let before = with_state(|state| state.next_tree_revision);
        let result = self.refresh_internal();
        let committed = with_state(|state| state.next_tree_revision) != before;
        FinishOutcome {
            error: result.err(),
            committed,
        }
    }

    /// 没有挂载界面时的命令收尾：报告 handler 的 fault、写错误与创建拒绝。
    ///
    /// 创建拒绝不是 flush 失败：它进入 `TurnReport.errors`，本 turn 已提交的
    /// 写入仍会呈现。
    pub(super) fn finish_command_without_ui(&mut self) -> Result<(), MountError> {
        if let Some(error) = with_state(|state| state.creation_error.take()) {
            with_state(|state| state.record_pending_mount_error(MountError::Creation(error)));
        }
        // 窗口全部关闭后没有绑定需要读取删除帧：延迟清理在 turn 收尾
        // 立即结算，而不是留给永远不会运行的刷新值阶段。没有树也永远走
        // 不到 step 0；已消费的提交（尤其是没有净变化的等值写入）必须
        // 在这里丢弃，否则会留到 runtime 结束。
        if self.tree_keys().is_empty() {
            self.settle_windowless_cleanup();
        }
        let fault = with_state(|state| state.fault.take());
        if let Some(fault) = fault {
            return Err(State::context_error(fault));
        }
        let write_error = with_state(|state| state.write_error.take());
        if let Some(error) = write_error {
            return Err(MountError::Write(error));
        }
        Ok(())
    }
}

pub(super) fn focus_replacement(
    state: &State,
    before: &[(usize, NodeId)],
    after: &[usize],
    old: usize,
    old_id: NodeId,
    tag: Option<&'static str>,
) -> Option<usize> {
    let index = before
        .iter()
        .position(|(slot, id)| *slot == old && *id == old_id)?;
    let tag = tag?;
    let live: BTreeSet<usize> = after.iter().copied().collect();
    // 候选必须仍是刷新前的同一身份；复用槽位上的新控件不能返场接任。
    let current =
        |(slot, id): &(usize, NodeId)| live.contains(slot) && state.element_is_current(*slot, *id);
    let same_tag =
        |candidate: &(usize, NodeId)| current(candidate) && state.element_tag(candidate.0) == tag;
    before[index + 1..]
        .iter()
        .find(|candidate| same_tag(candidate))
        .map(|(slot, _)| *slot)
        .or_else(|| {
            before[..index]
                .iter()
                .rev()
                .find(|candidate| same_tag(candidate))
                .map(|(slot, _)| *slot)
        })
        .or_else(|| {
            before[index + 1..]
                .iter()
                .find(|candidate| current(candidate))
                .map(|(slot, _)| *slot)
        })
        .or_else(|| {
            before[..index]
                .iter()
                .rev()
                .find(|candidate| current(candidate))
                .map(|(slot, _)| *slot)
        })
}

pub(super) fn text_length(local: &LocalState) -> usize {
    match local {
        LocalState::TextInput(editor) => editor.value.chars().count(),
        _ => 0,
    }
}

pub(super) fn abort_text_dispatch(state: &mut State, element: usize) {
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.lineage.abort_dispatch();
    }
}

/// 撤销派发只作用于同一个仍挂载的输入；失败的刷新可能已卸载它并复用槽位。
pub(super) fn abort_text_dispatch_if_current(state: &mut State, node: NodeId, element: usize) {
    if state.element_is_current(element, node) {
        abort_text_dispatch(state, element);
    }
}

/// handler 可能改写了值；刷新后把本地 caret/selection 夹回新值范围。
pub(super) fn clamp_local_edit(state: &mut State, element: usize) {
    if let LocalState::TextInput(editor) = state.element_local_mut(element) {
        editor.clamp_offsets();
    }
}

pub(super) fn set_local_selection(local: &mut LocalState, anchor: usize, focus: usize) {
    if let LocalState::TextInput(editor) = local {
        editor.caret = focus;
        editor.anchor = anchor;
        editor.selection = Some((anchor.min(focus), anchor.max(focus)));
    }
}
