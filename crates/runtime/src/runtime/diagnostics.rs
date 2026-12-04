//! runtime `diagnostics` 子模块。
//!
//! 诊断层：RuntimeDiagnostic、诊断 sink 与收集/报告入口。

use super::*;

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
            Self::NonWindowedFor { .. }
            | Self::StaleSource { .. }
            | Self::CleanupPanicked(_)
            | Self::WindowRequestFailed(_)
            | Self::CloseConfirmationNotShown { .. }
            | Self::FocusRestoreStale { .. }
            | Self::DeadlineFault(_)
            | Self::FactDeliveryFailed(_) => None,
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
