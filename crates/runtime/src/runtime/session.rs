//! runtime `session` 子模块。
//!
//! 会话层：会话状态、退出与排队会话动作。

use super::*;

impl State {
    /// 会话动作与窗口请求共用 Event/Delivery 阶段门，但只按目录键打开窗口。
    pub(crate) fn queue_session_request(
        &mut self,
        action: SessionAction,
    ) -> Result<(), SessionError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(SessionError::State(
                "session requests are only available during event or delivery handlers",
            ));
        }
        if self.session.quitting {
            return Err(SessionError::Ended);
        }
        if let SessionAction::Show(key) = action
            && !self.catalog.contains_key(key)
        {
            return Err(SessionError::UnknownWindow(key));
        }
        if self.turn.window_requests >= TurnBudget::DEFAULT.window_requests {
            self.turn.budget_exceeded = true;
            return Err(SessionError::BudgetExceeded);
        }
        self.turn.window_requests += 1;
        self.session.requests.push(action);
        Ok(())
    }
}

impl Runtime {
    /// 声明最后一个窗口关闭后的会话策略；每个 Runtime 一次。
    ///
    /// 必须在首个窗口打开或根树挂载之前调用。未声明时使用
    /// [`SessionPolicy::QuitOnLastClose`]；`StayResident` 的原生宿主要求同时
    /// 声明托盘，否则 `zenui-windows` 的 `Host::open` 拒绝启动。
    pub fn declare_session(&mut self, policy: SessionPolicy) -> Result<(), SessionError> {
        let mut state = self.state.borrow_mut();
        if state.session.declared {
            return Err(SessionError::AlreadyDeclared);
        }
        if state.runtime_started() {
            return Err(SessionError::RegistrationClosed);
        }
        state.session.policy = policy;
        state.session.declared = true;
        Ok(())
    }

    /// 当前应用会话策略；未声明时为 [`SessionPolicy::QuitOnLastClose`]。
    pub fn session_policy(&self) -> SessionPolicy {
        self.state.borrow().session.policy
    }

    /// 应用会话的 Copy handle；可在命令处理器中捕获并排队 show/quit。
    pub fn session(&self) -> SessionCtx {
        SessionCtx::new(self.state.borrow().id)
    }

    /// 应用会话是否仍在运行；显式退出后为 `false`。
    ///
    /// 关闭最后一个窗口是否结束宿主会话由 [`Runtime::session_policy`] 决定；
    /// Runtime 本身仍可由嵌入方重新打开窗口，除非已经显式退出。
    pub fn session_alive(&self) -> bool {
        !self.state.borrow().session.quitting
    }

    /// 结算 UI 处理器排队的会话动作，返回已应用的数量。
    ///
    /// 原生宿主在窗口请求之后调用；headless 驱动在同一 turn 的
    /// [`Runtime::apply_window_requests`] 之后调用。`Show` 按目录键重新打开
    /// 已关闭窗口；`Quit` 关闭全部 activation 并拒绝之后的窗口打开，排在同
    /// 一批次 `Quit` 之后的动作随之丢弃。显式退出不运行逐窗口的关闭确认。
    ///
    /// `Quit` 之前的动作按排队顺序应用；单个动作失败时继续应用后续动作，
    /// 再返回第一个错误。窗口契约失败同时记录为诊断，宿主继续消息循环；
    /// `Quit` 仍按其显式语义结束会话。
    pub fn apply_session_requests(&mut self) -> Result<usize, SessionError> {
        let requests = std::mem::take(&mut self.state.borrow_mut().session.requests);
        let mut applied = 0;
        let mut first_error = None;
        for action in requests {
            if !self.session_alive() {
                // quit 已在应用过程中结束会话；同一批次的后续动作不再有目标。
                break;
            }
            match action {
                SessionAction::Show(key) => {
                    if let Err(error) = self.show(key) {
                        self.record_request_failure(Some(key), &error);
                        first_error.get_or_insert(SessionError::Window(error));
                    } else {
                        applied += 1;
                    }
                }
                SessionAction::Quit => {
                    match self.quit() {
                        Ok(()) => applied += 1,
                        Err(error) => {
                            if let SessionError::Window(error) = &error {
                                self.record_request_failure(None, error);
                            }
                            first_error.get_or_insert(error);
                        }
                    }
                    break;
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(applied),
        }
    }

    /// 显式结束应用会话：关闭全部窗口并拒绝之后的窗口打开。
    ///
    /// 这是不可撤销的会话动作；应用需要确认时应在调用前完成。待决关闭 epoch
    /// 与关闭确认窗口随所属窗口一起释放，不调用新的关闭处理器。窗口请求与
    /// 尚未结算的会话动作被丢弃，模型与外观保留在 Runtime 中。
    ///
    /// 窗口释放后应用 owner（slot 0）也随会话释放：`Runtime::setup`、根
    /// factory 与 `app_owner()` 上登记的 cleanup 在这里恰好运行一次，随后
    /// 释放应用级 Signal/Memo。窗口关闭不会释放应用 owner；只有 quit 会。
    pub fn quit(&mut self) -> Result<(), SessionError> {
        let state = self.state.clone();
        context::install(&state, || {
            if with_state(|state| state.session.quitting) {
                return Ok(());
            }
            with_state(|state| state.session.quitting = true);
            {
                let mut state = self.state.borrow_mut();
                state.window_requests.clear();
                state.session.requests.clear();
            }
            // 目录窗口与 stage-one 的 open_window 都登记在同一个激活表里；
            // quit 不能只关闭目录条目，否则未声明的 activation 会在退出后保留。
            let contexts: Vec<WindowCtx> = {
                let state = self.state.borrow();
                state
                    .windows
                    .keys()
                    .filter_map(|key| state.window_ctx(key))
                    .collect()
            };
            let mut first_error = None;
            for window in contexts {
                match self.close_window(window) {
                    Ok(()) | Err(WindowError::Stale) => {}
                    Err(error) => {
                        first_error.get_or_insert(SessionError::Window(error));
                    }
                }
            }
            // 无窗口根挂载没有逐窗口 close 路径；会话结束时它同样随应用
            // owner 释放。先释放节点，再释放 owner，保持与窗口关闭相同的
            // 子 owner 先于父 owner 的顺序。
            let root = with_state(|state| {
                state.modal_cache.borrow_mut().remove(&TreeSlot::Root);
                state.trees.remove(&TreeSlot::Root)
            });
            if let Some(MountedTree { mut nodes, .. }) = root {
                self.release_nodes(&mut nodes);
                with_state(|state| {
                    state.drop_tree_binding_table(TreeSlot::Root);
                    state.reset_committed_cache(TreeSlot::Root);
                });
            }
            // 显式 quit 取消全部任务：窗口关闭已经取消窗口所有权任务，
            // 这里收走跨窗口存活的 app 任务与延迟任务；运行中的 worker 只
            // 观察取消令牌，不强制终止线程。
            with_state(State::cancel_all_tasks);
            // 应用 owner 随会话结束释放：`Runtime::setup`、根 factory 与
            // `app_owner()` 上登记的 cleanup 在这里恰好运行一次（quit
            // 幂等），并在 Signal/Memo 释放之前读取它们。
            with_state(|state| state.dispose_owner(0));
            // 应用 owner cleanup 的契约违反走会话通道；窗口错误优先。
            // cleanup 回调自身的 panic 已被释放批次收敛为诊断。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            let cleanup_error = creation
                .map(WindowError::Creation)
                .or_else(|| fault.map(|fault| WindowError::Mount(State::context_error(fault))))
                .or_else(|| write_error.map(|error| WindowError::Mount(MountError::Write(error))));
            if let Some(error) = cleanup_error {
                first_error.get_or_insert(SessionError::Window(error));
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }
}
