//! runtime `diagnostics` 子模块。
//!
//! 诊断层：RuntimeDiagnostic、诊断 sink 与收集/报告入口。

use super::*;
use zenui_view::StyleMountError;

/// Runtime 开发诊断；由下一次公开刷新报告或显式排空交付。
///
/// 非穷尽：诊断随运行时检查项增加；下游匹配必须保留通配分支。`Display`
/// 给出自包含的英文开发者消息，`MemoValueBinding` 的修复建议附在消息末尾，
/// 内容与 [`RuntimeDiagnostic::suggestion`] 共用同一来源。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuntimeDiagnostic {
    /// 未声明 `row-height` 的 `For` 超过 [`NON_WINDOWED_FOR_WARN_ROWS`]；
    /// 仍会全量挂载，诊断只提示 O(总行数) 的挂载成本。
    NonWindowedFor {
        /// 该 `For` 的全量行数。
        total_rows: usize,
    },
    /// 旧代际的 Signal/Memo 句柄读取了已经复用或退役的槽位；读取已拒绝。
    StaleSource {
        /// 旧句柄指向的槽位下标。
        slot: u32,
    },
    /// owner cleanup 回调或释放批次中的用户值析构 panic；释放链继续，
    /// panic 被收敛。
    CleanupPanicked(PanicInfo),
    /// 排队窗口请求、会话 `Show`、hide、关闭协议或应用级 `Quit` 的应用
    /// 契约失败：factory/首帧刷新、hide 或关闭协议被拒绝。请求已经结算，
    /// 宿主继续消息循环。失败发生在关闭之前时窗口保持失败前状态；关闭或
    /// quit 的 cleanup 失败是在窗口已经关闭（quit 时还会话已经结束）之后
    /// 报告的，不保证窗口仍存活。目标或来源窗口见
    /// `take_diagnostics_with_windows` 的归属。
    WindowRequestFailed(WindowError),
    /// `Confirm` 关闭处理器返回 `Pending`，但声明的确认窗口在关闭 turn
    /// 结束后仍不可见；父窗口按 `Deny` 失败关闭（fail closed），保持打开
    /// 并恢复输入。运行时在关闭请求结算时直接记录这条诊断，宿主据此继续
    /// 消息循环；它不经过 [`TurnReport`]。
    CloseConfirmationNotShown {
        /// 父窗口 activation。
        window: ActivationId,
        /// 父窗口目录键。
        key: String,
    },
    /// `text-input` 的 `value` 绑定来自 `Memo`（显式 `memo(...)` 或无参数
    /// 闭包降级的隐式 memo），同时声明了 `on:input`。
    ///
    /// `value` 直接绑定 `Signal<String>` 时，写入尝试代数让编辑器能结算一次
    /// 相等写回；memo 没有写入尝试代数，相等重算不推进值变化代数，编辑器
    /// 因此无法确认这次编辑已被处理。把 `value` 换成 `Signal<String>` 才能
    /// 观察相等写入；推荐写法见 [`RuntimeDiagnostic::suggestion`]。
    ///
    /// 每个绑定节点在挂载时只报告一次；同一窗口里的不同编辑器各自一条。
    MemoValueBinding {
        /// 把 `value` 绑定到 memo 的 `text-input` 节点；每个绑定节点在挂载
        /// 时报告一次。
        node: NodeId,
    },
    /// 焦点作用域关闭时要恢复的元素已经卸载或被复用；运行时按身份拒绝
    /// 恢复，按显式诊断报告，不回退到相邻节点。
    FocusRestoreStale {
        /// 打开作用域前保存的焦点身份；它已不是当前已提交元素。
        node: NodeId,
    },
    /// 宿主截止查询中一个来源失败；登记已转为 Faulted，不再参与后续查询。
    ///
    /// 宿主聚合查询产生它；tick 中来源的同类失效进入 [`TurnReport::errors`]
    /// 的 [`TurnError::Schedule`]，不重复记入诊断。
    DeadlineFault(DeadlineFault),
    /// 一个窗口生命周期事实接收槽失败（返回 `Err`、panic）或该批事实 turn
    /// 的 flush 失败。
    ///
    /// 隐藏/最终关闭本身已经生效，其他独立接收者继续收到同一事实；这是一条
    /// 可恢复诊断，宿主继续消息循环。
    FactDeliveryFailed(FactFailure),
    /// 响应式动态 `class` 在刷新期校验或驻留失败；元素保留上一次已提交的
    /// `StyleSet`，绝不 panic。
    StyleUpdateFailed {
        /// 更新失败的元素节点身份。
        node: NodeId,
        /// 具体的样式校验/驻留失败原因（保留全部非法 token）。
        error: StyleMountError,
    },
    /// 窗口化 `For` 的直接行根元素声明了跨行兄弟关系选择器（`+`、`~`、`peer-*`、
    /// `:has(+)`、`:has(~)`）；视口外未挂载行不参与兄弟匹配，且未挂载断档处会自动截断兄弟链。
    ///
    /// 每个窗口化 `For` 仅在挂载或刷新首次命中直接行根时报告一次；行内部元素的兄弟关系不触发本诊断。
    WindowedForSiblingRelation {
        /// 声明跨行兄弟关系选择器的直接行根元素节点身份。
        node: NodeId,
        /// 所属窗口化 `For` 的行带键。
        band: u64,
        /// 该 `For` 的逻辑总行数。
        total_rows: usize,
    },
}

/// 一条待交付的开发诊断及其产生时的窗口归属。
///
/// 归属在诊断产生时由当前生命周期动作决定，宿主排空时不需要再按 turn
/// 猜测窗口；同一队列仍由 `Runtime::take_diagnostics`、
/// `Runtime::take_diagnostics_with_windows` 与 `RefreshReport::diagnostics`
/// 共享，每条诊断只交付一次。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiagnosticEntry {
    pub(crate) window: Option<&'static str>,
    pub(crate) diagnostic: RuntimeDiagnostic,
}

impl RuntimeDiagnostic {
    /// 面向开发者的可执行建议；没有固定修复写法时返回 `None`。
    ///
    /// [`RuntimeDiagnostic::MemoValueBinding`] 返回推荐的 Signal 绑定形式，
    /// 宿主可以直接展示；`value` 直接绑定 `Signal<String>` 才能让相等写入
    /// 也结算文本编辑。
    pub const fn suggestion(&self) -> Option<&'static str> {
        match self {
            Self::MemoValueBinding { .. } => Some(
                "bind `value` to a Signal<String> instead: `value={draft}` with \
                 `on:input={move |value: String| draft.set(value)}`",
            ),
            Self::WindowedForSiblingRelation { .. } => Some(
                "use reactive state or logical row selectors (`first:`, `last:`, `odd:`, `even:`) \
                 on windowed `For` row roots instead of cross-row sibling selectors (`peer-*`, `+`, `~`)",
            ),
            Self::NonWindowedFor { .. }
            | Self::StaleSource { .. }
            | Self::CleanupPanicked(_)
            | Self::WindowRequestFailed(_)
            | Self::CloseConfirmationNotShown { .. }
            | Self::FocusRestoreStale { .. }
            | Self::DeadlineFault(_)
            | Self::FactDeliveryFailed(_)
            | Self::StyleUpdateFailed { .. } => None,
        }
    }
}

impl fmt::Display for RuntimeDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonWindowedFor { total_rows } => write!(
                f,
                "For mounted {total_rows} rows without a declared row-height; every row is mounted \
                 eagerly (the warning threshold is {NON_WINDOWED_FOR_WARN_ROWS})"
            ),
            Self::StaleSource { slot } => write!(
                f,
                "a stale Signal/Memo handle read reused slot {slot}; the read was rejected"
            ),
            Self::CleanupPanicked(panic) => write!(f, "cleanup panicked: {panic}"),
            Self::WindowRequestFailed(error) => write!(f, "window request failed: {error}"),
            Self::CloseConfirmationNotShown { window, key } => write!(
                f,
                "window {key} kept close request {window:?} without a visible confirmation window"
            ),
            Self::MemoValueBinding { node } => write!(
                f,
                "text-input `value` binding for {node:?} is a Memo while the element also declares \
                 `on:input`"
            ),
            Self::FocusRestoreStale { node } => write!(
                f,
                "focus scope restore target {node:?} is no longer mounted; focus was not restored \
                 to a neighbouring element"
            ),
            Self::DeadlineFault(fault) => write!(f, "{fault}"),
            Self::FactDeliveryFailed(failure) => {
                write!(f, "overlay lifecycle fact delivery failed: {failure}")
            }
            Self::StyleUpdateFailed { node, error } => {
                write!(f, "dynamic style update failed for {node:?}: {error}")
            }
            Self::WindowedForSiblingRelation {
                node,
                band,
                total_rows,
            } => write!(
                f,
                "windowed For row root {node:?} (band {band}, {total_rows} rows) declares a \
                 sibling-relation selector; unmounted rows outside the window do not participate \
                 in sibling matching"
            ),
        }?;
        // 建议只有一份来源：Display 附加 suggestion() 的文本，不另写一份。
        if let Some(suggestion) = self.suggestion() {
            write!(f, "; {suggestion}")?;
        }
        Ok(())
    }
}

impl State {
    /// 记录一条开发诊断，归属当前生命周期动作的窗口。
    ///
    /// `CleanupPanicked` 与 `StaleSource` 按值与记录时的窗口键去重：同一
    /// 窗口键下，同一条诊断在一次排空前只上报第一次；不同窗口键下即使消息
    /// 或槽位相同也各保留一条。`MemoValueBinding` 只在挂载时记录，每次挂载
    /// 都分配新的节点身份，因此它的按值去重只是防御性措施，正常路径上不会
    /// 合并任何一次挂载；刷新从不重新记录这条诊断。没有窗口键的诊断共享
    /// `None` 桶，同一桶内同值只保留一条。
    ///
    /// `NonWindowedFor` 不去重，因为每个 `For` 节点自己的
    /// `non_windowed_warned` 已经保证只上报一次；值去重会把总行数相同的
    /// 不同 `For`（可能属于不同窗口）合并成一条，让后者的归属丢失。
    ///
    /// 这个运行时队列**没有**条数上限，`WindowRequestFailed` 与
    /// `CloseConfirmationNotShown` 也不在上面按值去重的范围内。反复触发
    /// 失败却不排空的 headless 调用方会让队列持续增长；这类调用方应在
    /// 重试之间通过 [`Runtime::take_diagnostics`]、
    /// [`Runtime::take_diagnostics_with_windows`] 或 [`Runtime::refresh`]
    /// 排空诊断。
    pub(crate) fn push_diagnostic(&mut self, diagnostic: RuntimeDiagnostic) {
        let dedupe = matches!(
            &diagnostic,
            RuntimeDiagnostic::CleanupPanicked(_)
                | RuntimeDiagnostic::StaleSource { .. }
                | RuntimeDiagnostic::MemoValueBinding { .. }
        );
        if dedupe
            && self.diagnostics.iter().any(|entry| {
                entry.window == self.diagnostic_window && entry.diagnostic == diagnostic
            })
        {
            return;
        }
        self.diagnostics.push(DiagnosticEntry {
            window: self.diagnostic_window,
            diagnostic,
        });
    }
}

impl Runtime {
    /// 在 `window` 的诊断归属下运行一个窗口生命周期动作。
    ///
    /// 期间记录的开发诊断（包括 `with_state` 末尾 disposals 里的 cleanup
    /// panic）带上该窗口键，宿主排空时不再按 turn 猜测归属。嵌套调用恢复
    /// 外层归属；guard 在 unwind 时同样恢复。处理器 panic 已在各自的边界
    /// 内收敛，但用户值的析构 panic 仍可能穿过生命周期入口。
    pub(super) fn with_diagnostic_window<R>(
        &mut self,
        window: &'static str,
        action: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let _guard = DiagnosticWindowGuard::enter(&self.state, window);
        action(self)
    }

    /// 把一条已结算的请求失败记录为诊断，而不是留给宿主级错误通道。
    ///
    /// `window` 是请求的目标（`Show`）、来源（`Hide`）或实际发生故障的
    /// 窗口：关闭协议按故障位置归属，组内另一扇窗口的 cleanup 失败记到
    /// 那扇窗口，而不是发起关闭或回复的窗口。应用级 `Quit` 失败没有单一
    /// 窗口。`Pending` 关闭没有显示确认窗口时使用专用变体，保留父窗口
    /// activation 与目录键。
    ///
    /// 记录的变体不去重，运行时队列也没有条数上限（见
    /// [`State::push_diagnostic`]）；headless 调用方在重试之间应排空诊断，
    /// 否则每条失败都会留在队列里。
    pub(super) fn record_request_failure(
        &mut self,
        window: Option<&'static str>,
        error: &WindowError,
    ) {
        if !contained_request_error(error) {
            return;
        }
        let state = self.state.clone();
        let diagnostic = match (error, window) {
            (WindowError::Close(CloseError::ConfirmationNotShown), Some(key)) => {
                let activation = state.borrow().window_ctx(key).map(WindowCtx::activation_id);
                match activation {
                    Some(window) => RuntimeDiagnostic::CloseConfirmationNotShown {
                        window,
                        key: key.to_owned(),
                    },
                    None => RuntimeDiagnostic::WindowRequestFailed(error.clone()),
                }
            }
            _ => RuntimeDiagnostic::WindowRequestFailed(error.clone()),
        };
        let _guard = window.map(|key| DiagnosticWindowGuard::enter(&state, key));
        state.borrow_mut().push_diagnostic(diagnostic);
    }

    /// 取走自上次 [`Runtime::refresh`] 或本方法调用以来累积的开发诊断。
    ///
    /// headless 调用方通常改用 [`Runtime::refresh`]，同一次刷新报告会携带
    /// 这些诊断。各入口共享同一条队列，每条诊断只会被其中一次取走；原生
    /// 宿主需要窗口归属时改用 [`Runtime::take_diagnostics_with_windows`]。
    pub fn take_diagnostics(&mut self) -> Vec<RuntimeDiagnostic> {
        std::mem::take(&mut self.state.borrow_mut().diagnostics)
            .into_iter()
            .map(|entry| entry.diagnostic)
            .collect()
    }

    /// 取走累积的开发诊断，并附上产生时的窗口目录键。
    ///
    /// 归属由运行时在产生诊断的生命周期动作中记录：`show`/`open_window`
    /// 挂载、`hide`、关闭与确认协议释放 owner 产生的诊断归到该窗口；窗口
    /// turn 内的刷新、任务交付，以及没有窗口的根挂载返回 `None`。目录窗口
    /// 在宿主接管前的挂载仍保留自己的目录键；宿主在 `Host::open` 的启动
    /// 排空里整体取走它们，并在公开队列里报告为无窗口。与
    /// [`Runtime::take_diagnostics`] 和 [`Runtime::refresh`] 的报告共享同一
    /// 队列，每条诊断只从其中一个入口交付一次。
    pub fn take_diagnostics_with_windows(
        &mut self,
    ) -> Vec<(Option<&'static str>, RuntimeDiagnostic)> {
        std::mem::take(&mut self.state.borrow_mut().diagnostics)
            .into_iter()
            .map(|entry| (entry.window, entry.diagnostic))
            .collect()
    }
}

impl DiagnosticWindowGuard {
    pub(super) fn enter(state: &Rc<RefCell<State>>, window: &'static str) -> Self {
        let previous = state.borrow_mut().diagnostic_window.replace(window);
        Self {
            state: Rc::clone(state),
            previous,
        }
    }
}

impl Drop for DiagnosticWindowGuard {
    fn drop(&mut self) {
        self.state.borrow_mut().diagnostic_window = self.previous;
    }
}

/// 排队窗口/会话请求中可由诊断承载的应用契约失败。
///
/// 创建守卫、挂载/首帧刷新与关闭协议失败都只描述应用代码违反契约；失败
/// 发生在关闭之前时窗口保持失败前状态，关闭/quit 的 cleanup 失败则在窗口
/// 已经关闭之后报告。目标级拒绝（`Stale`、`WrongRuntime`、`State` 等）仍由
/// 入口错误表达。宿主用同一分类决定是否继续消息循环。
///
/// 与宿主 `zenui-windows` 的同名分类器必须保持同步：新增或移除受
/// containment 的变体时两边一起改。
pub(super) fn contained_request_error(error: &WindowError) -> bool {
    matches!(
        error,
        WindowError::Creation(_) | WindowError::Mount(_) | WindowError::Close(_)
    )
}
