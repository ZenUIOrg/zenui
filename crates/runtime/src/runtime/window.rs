//! runtime `window` 子模块。
//!
//! 窗口层：目录、打开/关闭生命周期、close epoch、activation 投递与窗口化行带。

use super::facts::WindowFactKind;
use super::state::*;
use super::turn::*;
use super::*;

impl State {
    pub(crate) fn window_ctx(&self, key: &'static str) -> Option<WindowCtx> {
        let record = self.windows.get(key)?;
        let live = self.window_is_live(key, record.activation, record.owner)
            && self.trees.contains_key(&TreeSlot::Window(key));
        live.then(|| WindowCtx::new(self.id, key, record.activation, record.owner, record.id))
    }

    pub(crate) fn window_is_visible(&self, key: &'static str) -> bool {
        self.windows
            .get(key)
            .is_some_and(|record| record.open && record.visible)
            && self.trees.contains_key(&TreeSlot::Window(key))
    }

    pub(super) fn tree_is_visible(&self, key: TreeSlot) -> bool {
        match key {
            TreeSlot::Root => self.trees.contains_key(&key),
            TreeSlot::Window(key) => self.window_is_visible(key),
        }
    }

    pub(super) fn first_visible_window(&self) -> Option<&'static str> {
        self.windows
            .keys()
            .copied()
            .find(|key| self.window_is_visible(key))
    }

    pub(super) fn hide_window(&mut self, key: &'static str) {
        // 隐藏窗口不再接受输入；宿主结算时即使看到请求也不能展示它。
        self.pending_context_menus.remove(key);
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if record.visible {
            record.visible = false;
            // 隐藏窗口不再接收输入：指针捕获、hover 与按压序列随可见性结束。
            self.release_pointer_tree(TreeSlot::Window(key));
            self.bump_window_revision();
            self.mark_tree_changed(TreeSlot::Window(key));
            self.commit_tree_revision(TreeSlot::Window(key));
            // 隐藏窗口不再发布呈现：清空发布基线，重新显示后的首次发布
            // 必须是完整根，不能用隐藏期间的旧 revision 猜 delta。
            if let Some(tree) = self.trees.get(&TreeSlot::Window(key)) {
                *tree.published.borrow_mut() = None;
            }
        }
    }

    pub(super) fn show_window(&mut self, key: &'static str) {
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if !record.visible {
            record.visible = true;
            self.bump_window_revision();
            // 隐藏期间的快照没有被发布；重新显示后的首次构建是完整根，
            // 不能拿隐藏期间累积的变更集猜 delta。
            self.mark_snapshot_full(TreeSlot::Window(key));
            self.mark_tree_changed(TreeSlot::Window(key));
            self.commit_tree_revision(TreeSlot::Window(key));
        }
    }

    pub(super) fn bump_window_revision(&mut self) {
        self.window_revision = self.window_revision.wrapping_add(1);
        self.bump_deadline_revision();
    }

    /// 按事件目标解析当前 activation 的窗口句柄。
    ///
    /// 目标属于另一个 runtime、窗口已关闭或同一目录键已重新打开（activation
    /// 换新）时返回 `None`；不回退到 nearest-target。
    pub(super) fn window_ctx_for_target(&self, target: WindowTarget) -> Option<WindowCtx> {
        if target.runtime_id() != self.id {
            return None;
        }
        let activation = target.activation_id();
        let (key, record) = self.windows.iter().find(|(_, record)| {
            record.id.slot() == activation.slot()
                && record.id.generation() == activation.generation()
        })?;
        Some(WindowCtx::new(
            self.id,
            key,
            record.activation,
            record.owner,
            record.id,
        ))
    }

    /// 窗口/activation 目标仍可接收输入；不做 nearest-target 回退。
    pub(super) fn intent_window_usable(&self, target: WindowTarget) -> bool {
        let Some(window) = self.window_ctx_for_target(target) else {
            return false;
        };
        self.window_live_in_tree(window)
            && self.window_is_visible(window.key)
            && !self.close_epochs.contains_key(window.key)
    }

    /// 指定树里是否还有这个行带的行窗口化 For；过期行带由宿主忽略。
    pub(super) fn tree_has_band(&self, key: TreeSlot, band: u64) -> bool {
        self.tree(key)
            .is_some_and(|tree| contains_band(self, &tree.nodes, band))
    }

    /// 一棵树里全部可寻址窗口的行带键；一次遍历服务整批校验。
    pub(super) fn tree_band_keys(&self, key: TreeSlot) -> BTreeSet<u64> {
        let mut bands = BTreeSet::new();
        if let Some(tree) = self.tree(key) {
            collect_band_keys(self, &tree.nodes, &mut bands);
        }
        bands
    }

    /// 行带所属的 `For` payload；行带已随 owner 释放时返回 `None`。
    pub(super) fn for_payload_for_band(&self, key: TreeSlot, band: u64) -> Option<u32> {
        self.tree(key)
            .and_then(|tree| find_for_payload(self, &tree.nodes, band))
    }

    pub(super) fn window_live_in_tree(&self, window: WindowCtx) -> bool {
        self.trees
            .get(&TreeSlot::Window(window.key))
            .is_some_and(|tree| {
                tree.owner == window.owner
                    && self.window_is_live(window.key, window.activation, window.owner)
            })
    }

    pub(crate) fn window_is_live(&self, key: &'static str, activation: u32, owner: u32) -> bool {
        let open = self.windows.get(key).is_some_and(|record| {
            record.open && record.activation == activation && record.owner == owner
        });
        open && self
            .owners
            .get(&owner)
            .is_some_and(|record| !record.disposed)
    }

    pub(crate) fn begin_window(&mut self, key: &'static str) -> (ActivationId, u32) {
        self.window_factory_ran = true;
        // 旧 activation 的处理器不能进入新 factory；正常关闭已经清理过。
        let drop_handler = self.drop_handlers.remove(key);
        self.defer_value_drop(drop_handler);
        let keydown = self.keydown_handlers.remove(key);
        self.defer_value_drop(keydown);
        let commands = self.command_handlers.remove(key);
        self.defer_value_drop(commands);
        let menu_state = self.menu_state_handlers.remove(key);
        self.defer_value_drop(menu_state);
        let generation = self
            .windows
            .get(key)
            .map_or(1, |record| record.activation + 1);
        // 槽位是 runtime 全局的：同一次目录打开得到不同令牌，重新打开换新槽。
        let slot = self.next_activation_slot;
        self.next_activation_slot = self.next_activation_slot.saturating_add(1).max(1);
        let id = ActivationId::new(slot, generation);
        let owner = self.create_owner(Some(0));
        self.windows.insert(
            key,
            WindowRecord {
                activation: generation,
                id,
                owner,
                open: true,
                visible: true,
            },
        );
        self.bump_window_revision();
        (id, owner)
    }

    pub(crate) fn mark_window_closed(&mut self, key: &'static str) {
        // 处理器闭包是用户代码；摘除后在 State 借用之外析构，单条 panic
        // 不能穿过 close_window/quit。
        let close = self.close_handlers.remove(key);
        self.defer_value_drop(close);
        let drop_handler = self.drop_handlers.remove(key);
        self.defer_value_drop(drop_handler);
        let keydown = self.keydown_handlers.remove(key);
        self.defer_value_drop(keydown);
        let commands = self.command_handlers.remove(key);
        self.defer_value_drop(commands);
        let menu_state = self.menu_state_handlers.remove(key);
        self.defer_value_drop(menu_state);
        // 关闭的 activation 不能留下待宿主取走的节点菜单请求。
        self.pending_context_menus.remove(key);
        let Some(record) = self.windows.get_mut(key) else {
            return;
        };
        if record.open || record.visible {
            record.open = false;
            record.visible = false;
            self.bump_window_revision();
        }
    }

    /// 记录 UI 处理期的窗口请求；只允许来自仍存活窗口的 Event/Delivery 处理器。
    /// 当前命令 handler 内发起的关闭来源；普通 UI 回调是程序化关闭。
    pub(crate) fn close_request_source(&self) -> Option<CloseSource> {
        self.active_close_source
    }

    pub(crate) fn queue_window_request(
        &mut self,
        request: WindowRequest,
    ) -> Result<(), WindowError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(WindowError::State(
                "window requests are only available during event or delivery handlers",
            ));
        }
        if !self.window_live_in_tree(request.from) {
            return Err(WindowError::Stale);
        }
        if let WindowAction::Show(key) = request.action
            && !self.catalog.contains_key(key)
        {
            return Err(WindowError::UnknownWindow(key));
        }
        if self.turn.window_requests >= TurnBudget::DEFAULT.window_requests {
            self.turn.budget_exceeded = true;
            return Err(WindowError::BudgetExceeded);
        }
        self.turn.window_requests += 1;
        self.window_requests.push(request);
        Ok(())
    }

    /// factory 注册入口共用的阶段、owner 与 activation 校验。
    pub(super) fn ensure_factory_registration(
        &self,
        window: WindowCtx,
        message: &'static str,
    ) -> Result<(), WindowError> {
        if self.phase != Phase::Setup || self.current_owner != Some(window.owner) {
            return Err(WindowError::State(message));
        }
        if !self.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        Ok(())
    }

    /// 在窗口 factory 中登记关闭处理器；必须是该 activation 自己的 Setup。
    ///
    /// 被拒绝的 `handler` 登记到 [`State::pending_value_drops`]，由公开入口
    /// `WindowCtx::on_close` 在借用之外析构；处理器闭包捕获的用户 `Drop`
    /// 因此不会在 State 借用内重入 runtime。
    pub(crate) fn register_close_handler(
        &mut self,
        window: WindowCtx,
        handler: CloseHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "close handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.close_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a close handler is already registered for this activation",
            ));
        }
        self.close_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记文件拖放处理器；必须是该 activation 自己的 Setup。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_drop_handler(
        &mut self,
        window: WindowCtx,
        handler: DropHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "drop handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.drop_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a drop handler is already registered for this activation",
            ));
        }
        self.drop_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记窗口根 keydown fallback；每个 activation 一次。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_keydown_handler(
        &mut self,
        window: WindowCtx,
        handler: WindowKeyDownHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "keydown handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.keydown_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a keydown handler is already registered for this activation",
            ));
        }
        self.keydown_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 确认窗口读取父窗口当前 epoch 的请求；普通窗口或没有待决请求时为 `None`。
    pub(crate) fn close_request_for(
        &self,
        window: WindowCtx,
    ) -> Result<Option<CloseRequest>, WindowError> {
        if !self.window_is_live(window.key, window.activation, window.owner) {
            return Err(WindowError::Stale);
        }
        let Some(entry) = self.catalog.get(window.key) else {
            return Err(WindowError::UnknownWindow(window.key));
        };
        let WindowRole::CloseConfirmation { parent } = entry.spec.role() else {
            return Ok(None);
        };
        let Some(epoch) = self.close_epochs.get(parent) else {
            return Ok(None);
        };
        if epoch.confirmation != window.key
            || !self.window_is_live(
                epoch.parent.key,
                epoch.parent.activation,
                epoch.parent.owner,
            )
        {
            return Ok(None);
        }
        Ok(Some(CloseRequest::new(self.id, epoch.parent, epoch.id)))
    }

    /// 记录一次回复；第一个有效回复赢得 epoch，其余返回 `Stale`。
    pub(crate) fn queue_close_reply(
        &mut self,
        request: CloseRequest,
        reply: CloseReply,
    ) -> Result<(), WindowError> {
        if !matches!(self.phase, Phase::Event | Phase::Delivery) {
            return Err(WindowError::State(
                "close replies are only available during event or delivery handlers",
            ));
        }
        let epoch = self.close_epochs.get(request.parent.key);
        let valid = epoch.is_some_and(|epoch| {
            epoch.id == request.epoch
                && epoch.parent == request.parent
                && epoch.reply.is_none()
                && self.window_is_live(
                    request.parent.key,
                    request.parent.activation,
                    request.parent.owner,
                )
        });
        if !valid {
            return Err(WindowError::Stale);
        }
        let Some(epoch) = self.close_epochs.get_mut(request.parent.key) else {
            return Err(WindowError::Stale);
        };
        epoch.reply = Some(reply);
        self.close_replies
            .push(CloseReplyRequest { request, reply });
        Ok(())
    }

    /// 目录中绑定到 `parent` 的确认窗口；目录校验保证至多一个。
    pub(crate) fn confirmation_window(&self, parent: &'static str) -> Option<&'static str> {
        self.catalog.iter().find_map(|(key, entry)| {
            (entry.spec.confirmation_parent() == Some(parent)).then_some(*key)
        })
    }

    /// 作为某个待决 epoch 确认窗口的父窗口 identity。
    pub(crate) fn pending_parent_for_confirmation(&self, key: &'static str) -> Option<WindowCtx> {
        self.close_epochs
            .values()
            .find(|epoch| epoch.confirmation == key)
            .map(|epoch| epoch.parent)
    }

    /// 该 activation 是否有待决关闭；待决期间窗口所有权交付延迟到 epoch 解除。
    ///
    /// 只匹配同一 activation：旧 epoch 不会拦住重开后的新窗口。
    pub(crate) fn window_close_pending(&self, window: WindowCtx) -> bool {
        self.close_epochs
            .get(window.key)
            .is_some_and(|epoch| epoch.parent == window)
    }

    pub(super) fn element_accepts_input(&self, element: usize) -> bool {
        self.tree_for_element(element).is_some_and(|key| match key {
            TreeSlot::Root => true,
            TreeSlot::Window(key) => self.window_accepts_input(key),
        })
    }

    /// 正常关闭只取消窗口所有权交付；app 所有权任务按声明继续存活。
    pub(crate) fn cancel_window(&mut self, key: &'static str, activation: u32) {
        self.cancel_window_tasks(key, activation);
        self.mark_window_closed(key);
    }

    /// 失败的挂载还取消在该 setup 子树中启动的任务，包括 app 所有权任务。
    pub(crate) fn abort_window(&mut self, key: &'static str, activation: u32, owner: u32) {
        self.cancel_window_tasks(key, activation);
        self.cancel_tasks_started_under(owner);
        self.mark_window_closed(key);
    }
}

impl Runtime {
    /// 失败的计划先撤销交付，再释放已创建的界面与 Owner。
    ///
    /// `pending_mark` 是打开操作开始时的暂存队列长度：收尾只撤销本次打开
    /// 追加的记录。更早的公开刷新暂存项属于另一个操作，必须保留给下一次
    /// 普通 turn，不能被一次失败的打开静默清空。
    pub(super) fn abort_open(
        &mut self,
        key: &'static str,
        activation: u32,
        owner: u32,
        tree: Option<Vec<MountedNode>>,
        pending_mark: usize,
    ) {
        with_state(|state| state.abort_window(key, activation, owner));
        if let Some(mut nodes) = tree {
            self.release_nodes(&mut nodes);
        }
        // `with_state` 在返回前 drain 释放批次，因此 dispose_owner 登记的
        // cleanup 已经运行完毕，包括它们新记录的错误。
        with_state(|state| {
            state.dispose_owner(owner);
            state.drop_tree_binding_table(TreeSlot::Window(key));
        });
        // 被放弃的 activation 不能把 factory/memo/cleanup 的错误旁路留给
        // 后续 turn：在收尾之后取走并清掉。失败的打开没有 turn 报告可以
        // 交付它们；已释放 Store 的读取器也在这里一并回收。
        with_state(|state| {
            state.fault = None;
            state.write_error = None;
            state.creation_error = None;
            state.structure_write = None;
            state.structure_write_scopes.clear();
            state.refresh_errors.clear();
            state.turn.pending_errors.truncate(pending_mark);
            state.prune_store_readers();
        });
        // 被放弃的挂载是最后一棵树时，之后没有绑定会再运行刷新 step 0 与
        // 值阶段：与其它无窗口入口一样立即结算延迟清理并丢弃已消费的提交
        // 日志。仍存活的树还要在下一步值阶段消费这份日志，不能提前丢弃。
        if with_state(|state| state.trees.is_empty()) {
            self.settle_windowless_cleanup();
        }
    }

    /// 声明静态窗口目录；声明本身不运行 factory，也不挂载界面。
    ///
    /// 目录必须先于任何窗口 factory，并且只声明一次。重复键在
    /// [`WindowCatalog::window`] 立即报错；缺失或多个 primary 在这里报错。
    pub fn declare_windows(
        &mut self,
        declare: impl FnOnce(&mut WindowCatalog) -> Result<(), CatalogError>,
    ) -> Result<(), CatalogError> {
        {
            let state = self.state.borrow();
            if state.catalog_declared {
                return Err(CatalogError::AlreadyDeclared);
            }
            if state.runtime_started() {
                return Err(CatalogError::DeclaredAfterWindow);
            }
        }
        let mut catalog = WindowCatalog::new();
        declare(&mut catalog)?;
        let (entries, primary) = catalog.finish()?;
        let mut state = self.state.borrow_mut();
        state.catalog = entries;
        state.primary = Some(primary);
        state.catalog_declared = true;
        Ok(())
    }

    /// 目录声明的 primary 键；尚未声明目录时为 `None`。
    pub fn primary_key(&self) -> Option<&'static str> {
        self.state.borrow().primary
    }

    /// 窗口打开、关闭、隐藏或显示时递增的修订号；无变化时宿主可跳过扫描。
    pub fn window_revision(&self) -> u64 {
        self.state.borrow().window_revision
    }

    /// 当前仍存活的窗口及目录描述，按目录键排序。
    ///
    /// 原生宿主用它增量同步 HWND；headless 调用方通常直接按键操作。
    pub fn windows(&self) -> Vec<WindowInfo> {
        let state = self.state.borrow();
        state
            .windows
            .keys()
            .filter_map(|key| {
                let window = state.window_ctx(key)?;
                let spec = state.catalog.get(key)?.spec;
                Some(WindowInfo {
                    window,
                    spec,
                    visible: state.window_is_visible(key),
                })
            })
            .collect()
    }

    /// 显示目录中的窗口：未打开时运行 factory 产生新 activation；已打开时只聚焦，
    /// 隐藏的窗口恢复可见且不重跑 factory。
    ///
    /// factory 失败仍消耗这一代 activation；下一次成功打开使用新一代。
    /// 挂载或首帧刷新失败会释放新窗口并让它保持关闭。
    /// primary 窗口由 Host 首次显示；headless 调用方按目录键选择。
    /// 显式退出之后返回 [`WindowError::State`]，不再打开窗口。
    /// 挂载与首帧刷新产生的开发诊断归到这个窗口；确认窗口由内部 `show`
    /// 覆盖为它自己的键。
    pub fn show(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        self.with_diagnostic_window(key, |runtime| runtime.show_inner(key))
    }

    pub(super) fn show_inner(&mut self, key: &'static str) -> Result<WindowCtx, WindowError> {
        if self.state.borrow().session.quitting {
            return Err(WindowError::State("the application session has ended"));
        }
        if self.state.borrow().terminating_windows.contains(key) {
            return Err(WindowError::State("the window is terminating"));
        }
        let factory = {
            let state = self.state.borrow();
            let entry = state
                .catalog
                .get(key)
                .ok_or(WindowError::UnknownWindow(key))?;
            Rc::clone(&entry.factory)
        };
        if self.state.borrow().trees.contains_key(&TreeSlot::Root) {
            return Err(WindowError::State(
                "cannot show a window while a headless root is mounted",
            ));
        }
        let live = self.state.borrow().window_ctx(key);
        if let Some(window) = live {
            let mut state = self.state.borrow_mut();
            state.show_window(key);
            state.focused_window = Some(key);
            drop(state);
            return Ok(window);
        }
        self.open_window_at(key, move |window| factory(window))
    }

    /// 该 activation 是否在 factory 中注册了 `on_drop` 处理器。
    ///
    /// 原生宿主只在窗口可见且这里返回 `true` 时注册 OLE drop target；已关闭、
    /// 过期或外部 Runtime 的窗口返回 `false`。
    pub fn window_has_drop_handler(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_live_in_tree(window)
            && state.drop_handlers.contains_key(window.key)
    }

    /// 隐藏窗口：保留 activation、树、焦点与本地编辑状态，只停止输入与呈现。
    ///
    /// 参与待决关闭的窗口先按 Deny 结算：隐藏父窗口会恢复其输入与焦点后再隐藏；
    /// 隐藏确认窗口等于关闭确认窗口，父窗口回到可编辑状态。Deny 释放确认
    /// 窗口产生的诊断归到被释放的确认窗口，其余归到这个窗口。
    pub fn hide(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| runtime.hide_inner(window))
    }

    pub(super) fn hide_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            if with_state(|state| state.terminating_windows.contains(window.key)) {
                return Err(WindowError::State("the window is terminating"));
            }
            // 隐藏任何参与待决关闭的窗口都先按 Deny 结算，绝不隐式丢弃编辑。
            // Deny 的 cleanup 错误不能阻止隐藏本身：错误在窗口已经按 Deny
            // 结算后返回给调用方，原生可见性仍与运行时状态同步。
            let mut first_error = None;
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
                && let Err(failure) = self.deny_close(parent)
            {
                first_error.get_or_insert(failure.error);
            }
            if !with_state(|state| state.window_live_in_tree(window)) {
                return match first_error {
                    Some(error) => Err(error),
                    None => Ok(()),
                };
            }
            if with_state(|state| state.close_epochs.contains_key(window.key))
                && let Err(failure) = self.deny_close(window)
            {
                first_error.get_or_insert(failure.error);
            }
            if with_state(|state| state.window_live_in_tree(window)) {
                // 先标记隐藏并停止输入/截止参与，再在节点与 owner 存活时交付
                // 一次 WindowHidden；重复 hide 不重复通知。
                let was_visible = with_state(|state| state.window_is_visible(window.key));
                {
                    let mut state = state.borrow_mut();
                    state.hide_window(window.key);
                    if state.focused_window == Some(window.key) {
                        state.focused_window = state.first_visible_window();
                    }
                }
                if was_visible {
                    let failures = self
                        .deliver_window_fact(TreeSlot::Window(window.key), WindowFactKind::Hidden);
                    self.record_fact_failures(failures);
                }
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(()),
            }
        })
    }

    /// 向窗口投递一次已接受的文件拖放。
    ///
    /// 路径按给定顺序交给该 activation 在 factory 中注册的 `on_drop` 处理器；
    /// 处理器在 `Phase::Event` 中运行一次，可以写 Store/Signal、排队窗口请求与
    /// 启动任务。重复路径与 Unicode 原样保留，不做去重或规范化。
    ///
    /// 外部 Runtime 的窗口、已关闭/过期的 activation、隐藏窗口、等待关闭确认的
    /// 窗口、空路径与没有处理器的窗口都在进入事件阶段前拒绝。处理器返回的
    /// `Err` 或 panic 不成为入口错误：它们和 flush 失败一起进入返回的
    /// [`TurnReport::errors`]，已提交写入保留。
    ///
    /// `changed` 与 `reveal` 按 turn 开始时的已提交影子与收尾之后比较全部树：
    /// 收尾 flush 发布早先失败 turn 保留的帧同样置位，等值提交与快照不可见
    /// 的状态不置位。拖放没有单一目标树，显露标志合并所有受影响的树。
    pub fn drop_files(
        &mut self,
        window: WindowCtx,
        paths: Vec<PathBuf>,
    ) -> Result<TurnReport, DropError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(DropError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(DropError::Stale);
            }
            if paths.is_empty() {
                return Err(DropError::Empty);
            }
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(DropError::Hidden);
            }
            if with_state(|state| {
                state.close_epochs.contains_key(window.key)
                    || state.pending_parent_for_confirmation(window.key).is_some()
            }) {
                return Err(DropError::Suspended);
            }
            let Some(handler) = with_state(|state| state.drop_handlers.get(window.key).cloned())
            else {
                return Err(DropError::NoHandler);
            };
            with_state(State::begin_turn);
            let _turn = TurnScopeGuard::adopt(Rc::clone(&state));
            let _phase = self.enter_event_phase();
            // 拖放没有单一目标树：收尾与排队 Intent 可能发布任一树的保留
            // 帧并结算焦点，changed 与 reveal 都按 turn 开始时的已提交影子
            // 比较全部树。
            let frames = CommittedFrameBaseline::capture();
            let writes_before = with_state(State::write_witness);
            let revision_before = with_state(|state| state.next_tree_revision);
            let outcome = if self.charge_handler() {
                Ok(HandlerOutcome::Ok)
            } else {
                let mut handler = handler.borrow_mut();
                catch_panic(|| handler(DropEvent::new(window, paths)))
            };
            // 回到 Idle 再收尾：本 turn 排队的 Intent 在收尾里按 FIFO
            // 执行，turn 内重入会被拒绝。guard 在出口恢复进入前的阶段。
            with_state(|state| state.phase = Phase::Idle);
            let mut report = TurnReport::default();
            record_handler_outcome(outcome, &mut report);
            self.finish_turn_committed(&mut report);
            let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
            let handler_wrote = with_state(State::write_witness) != writes_before;
            let diff = frames.diff_since_all();
            if diff.moved || (turn_committed && handler_wrote) {
                report.mark_changed();
            }
            report.merge_reveal(diff.reveal);
            Ok(report)
        })
    }

    /// 打开一个 headless 窗口 activation；factory 每次打开都会重新执行。
    ///
    /// 这是 stage-one 的单窗口兼容入口，声明窗口目录后不再可用；
    /// 多窗口使用 [`Runtime::declare_windows`] 与 [`Runtime::show`]。
    /// factory 失败仍消耗 activation，下一次打开使用新一代。
    pub fn open_window(
        &mut self,
        key: &'static str,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<WindowCtx, WindowError> {
        {
            let state = self.state.borrow();
            if state.session.quitting {
                return Err(WindowError::State("the application session has ended"));
            }
            if state.catalog_declared {
                return Err(WindowError::State(
                    "open_window cannot be used after a catalog is declared",
                ));
            }
            if !state.trees.is_empty() {
                return Err(WindowError::Unsupported(
                    "a second headless window while one is mounted",
                ));
            }
        }
        self.with_diagnostic_window(key, |runtime| runtime.open_window_at(key, factory))
    }

    pub(super) fn open_window_at(
        &mut self,
        key: &'static str,
        factory: impl Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
    ) -> Result<WindowCtx, WindowError> {
        let state = self.state.clone();
        context::install(&state, || {
            // 失败的窗口挂载回滚本次挂载记录的补丁，不把已释放节点的
            // 记录留给后续消费者。
            let patch_mark = with_state(|state| state.binding_patches.mark());
            // 失败的打开只撤销本次操作追加的暂存错误。
            let pending_mark = with_state(|state| state.turn.pending_errors.len());
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            let (activation_id, owner) = with_state(|state| state.begin_window(key));
            let activation = activation_id.generation();
            let window = WindowCtx::new(state.borrow().id, key, activation, owner, activation_id);
            let plan = with_owner(owner, || {
                let _phase = PhaseGuard::enter(Phase::Setup);
                // factory 及其根 owner 属于这扇窗口的树：在这里登记的截止来源
                // 必须随窗口可见性/待决关闭门控，而不是被当成无树的应用来源。
                with_tree_context(TreeSlot::Window(key), || catch_panic(|| factory(window)))
            });
            let plan = match plan {
                Ok(Ok(plan)) => plan,
                Ok(Err(error)) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(error));
                }
                Err(panic) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(MountError::Panic(panic)));
                }
            };
            if let Some(id) = with_state(|state| state.missing_command_handler(key)) {
                with_state(|state| state.binding_patches.rollback(patch_mark));
                self.abort_open(key, activation, owner, None, pending_mark);
                return Err(WindowError::Command(CommandError::MissingHandler(id)));
            }
            let tree = match with_tree_context(TreeSlot::Window(key), || {
                self.mount_plan(plan, owner, None)
            }) {
                Ok(tree) => tree,
                Err(error) => {
                    with_state(|state| state.binding_patches.rollback(patch_mark));
                    self.abort_open(key, activation, owner, None, pending_mark);
                    return Err(WindowError::Mount(error));
                }
            };
            if let Some(fault) = with_state(|state| state.fault.take()) {
                with_state(|state| state.binding_patches.rollback(patch_mark));
                self.abort_open(key, activation, owner, Some(tree), pending_mark);
                return Err(WindowError::Mount(MountError::Context {
                    operation: fault.operation,
                    phase: fault.phase,
                }));
            }
            with_state(|state| {
                state.put_tree(
                    TreeSlot::Window(key),
                    MountedTree {
                        nodes: tree,
                        owner,
                        focused: None,
                        focused_id: None,
                        focused_tag: None,
                        focus_scopes: Vec::new(),
                        settle_before: None,
                        revision: 0,
                        snapshot: RefCell::new(None),
                        published: RefCell::new(None),
                        committed: None,
                    },
                );
                state.reset_snapshot_track(TreeSlot::Window(key));
                state.mark_tree_changed(TreeSlot::Window(key));
                state.phase = Phase::Idle;
            });
            if let Err(error) = self.refresh_internal() {
                let nodes = with_state(|state| {
                    state
                        .trees
                        .remove(&TreeSlot::Window(key))
                        .map(|tree| tree.nodes)
                });
                self.abort_open(key, activation, owner, nodes, pending_mark);
                return Err(WindowError::Mount(error));
            }
            with_state(|state| state.focused_window = Some(key));
            Ok(window)
        })
    }

    /// 关闭 activation：释放窗口 UI、取消窗口所有权交付；应用级模型保留。
    ///
    /// 参数是待决关闭的确认窗口时按 Deny 结算；参数是有待决 epoch 的父窗口时，
    /// 确认窗口与父窗口作为一组释放，不留悬挂提示。释放 owner 的 cleanup
    /// panic 等诊断归到实际被释放的那个窗口。
    ///
    /// 这条入口绕过目录关闭策略，不调用 close handler。owner cleanup 中隐式
    /// 创建被拒绝时返回 [`WindowError::Creation`]——此时窗口**已经关闭**，
    /// 错误只描述 cleanup 契约违反；cleanup 里并发的 Context/Write 错误以
    /// [`WindowError::Mount`] 返回。三类错误同时出现时按 Creation →
    /// Context → Write 的优先级返回，其余已消费。调用方必须把窗口视为
    /// 已释放，不能重试。
    pub fn close_window(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| runtime.close_window_inner(window))
    }

    pub(super) fn close_window_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            if with_state(|state| state.terminating_windows.contains(window.key)) {
                return Err(WindowError::State("the window is terminating"));
            }
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
            {
                return self.deny_close(parent).map_err(|failure| failure.error);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return self
                    .release_close_group(window.key)
                    .map_err(|failure| failure.error);
            }
            self.close_window_now(window)
        })
    }

    /// 走目录声明的关闭策略；程序化关闭的来源是 [`CloseSource::Programmatic`]。
    pub fn request_close(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.request_close_from(window, CloseSource::Programmatic)
    }

    /// 走目录声明的关闭策略：Immediate 直接释放；Confirm 建立或复用 epoch。
    ///
    /// 隐藏的 Confirm 窗口先恢复可见，再走关闭协议，避免不可见的确认提示；
    /// 确认窗口在待决 epoch 中的关闭请求等价于 Deny。关闭 turn 产生的诊断
    /// 按故障位置归属：请求窗口自己的失败归到请求窗口，Deny/Allow 释放的
    /// 确认窗口 cleanup 失败归到确认窗口；挂载确认窗口的诊断归到确认窗口。
    ///
    /// close handler 中隐式创建被拒绝时返回 [`WindowError::Creation`]：epoch
    /// 被撤销，窗口**保持打开**且可继续交互，错误只描述处理器契约违反。
    /// 这与 [`Runtime::close_window`] 的 cleanup 拒绝相反——后者发生在窗口
    /// 已经关闭之后。处理器同时记录 Context/Write 错误时，本入口只返回一个
    /// typed 错误，优先级 Creation → Context → Write；其余错误已消费，不会
    /// 留给之后无关的刷新。处理器自身的创建拒绝走顶层
    /// [`WindowError::Creation`]；[`WindowError::Mount`] 仍可能因确认窗口
    /// 的 show/首帧刷新失败而携带内层 `MountError::Creation`（Pending 分支）。
    ///
    /// close handler panic 被 contain 为
    /// [`CloseError::HandlerPanicked`]：epoch 撤销、窗口保持打开，panic 前
    /// 已提交的写入仍在这个关闭 turn 内 flush。该错误携带的 [`TurnReport`]
    /// 首项是同一个 `HandlerPanicked`，其后按固定顺序是：处理器创建拒绝、
    /// 处理器 Context/Write、处理器预算、首个 flush 失败、收尾残留
    /// Context/Write、收尾暂存的焦点/blur 处理器结果与创建拒绝、结构写入
    /// 标记、绑定 fault、cleanup panic、多树其余失败与收尾预算。关闭入口
    /// 运行在既有 turn 内（内部路径）时，处理器创建拒绝与处理器预算留给
    /// 外层 turn，Context/Write 经收尾通道进入本报告。非 panic 的关闭结果
    /// 仍只走 `WindowError` 通道。
    ///
    /// 可由诊断承载的失败（`Creation`、`Mount`、`Close`）同时记录为
    /// [`RuntimeDiagnostic::WindowRequestFailed`]；`Pending` 关闭没有显示
    /// 确认窗口时改用 [`RuntimeDiagnostic::CloseConfirmationNotShown`]。
    /// Deny 的焦点恢复失败与确认窗口 cleanup 失败可以同时发生：确认窗口的
    /// 错误保持返回并记录的优先级，焦点失败在发生处记录为父窗口的诊断，
    /// 两条失败各自恰好记录一次。原生宿主据此继续消息循环，headless
    /// 调用方仍从返回值读取 typed 错误。
    pub fn request_close_from(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), WindowError> {
        let result = self.with_diagnostic_window(window.key(), |runtime| {
            runtime.request_close_from_inner(window, source)
        });
        match result {
            Ok(()) => Ok(()),
            Err(failure) => {
                self.record_request_failure(Some(failure.window), &failure.error);
                Err(failure.error)
            }
        }
    }

    pub(super) fn request_close_from_inner(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        let at_source = |error| CloseFailure::at(window.key(), error);
        if window.runtime != state.borrow().id {
            return Err(at_source(WindowError::WrongRuntime));
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(at_source(WindowError::Stale));
            }
            if let Some(parent) =
                with_state(|state| state.pending_parent_for_confirmation(window.key))
            {
                return self.deny_close(parent);
            }
            let Some(policy) = with_state(|state| {
                state
                    .catalog
                    .get(window.key)
                    .map(|entry| entry.spec.policy())
            }) else {
                return Err(at_source(WindowError::UnknownWindow(window.key)));
            };
            if policy == ClosePolicy::Confirm {
                if !with_state(|state| state.window_is_visible(window.key)) {
                    self.show(window.key).map_err(at_source)?;
                }
                if let Some(confirmation) = with_state(|state| {
                    state
                        .close_epochs
                        .get(window.key)
                        .map(|epoch| epoch.confirmation)
                }) {
                    // 确认窗口的 factory/首帧失败仍归到发起关闭的窗口：
                    // 它描述的是这次关闭请求，而不是确认窗口自己的 cleanup。
                    self.show(confirmation).map_err(at_source)?;
                    return Ok(());
                }
                return self.begin_confirm_close(window, source);
            }
            self.close_window_now(window).map_err(at_source)
        })
    }

    /// 确认窗口的工厂读取父窗口当前关闭请求。
    pub fn confirmation_request(
        &self,
        window: WindowCtx,
    ) -> Result<Option<CloseRequest>, WindowError> {
        let state = self.state.borrow();
        if window.runtime != state.id {
            return Err(WindowError::WrongRuntime);
        }
        state.close_request_for(window)
    }

    /// 窗口当前是否接收输入；待决关闭的父窗口在 Deny/Allow 前保持挂起。
    pub fn window_accepts_input(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
            && state.window_accepts_input(window.key)
    }

    /// 结算 UI 处理器排队的窗口请求与关闭回复，返回已应用的数量。
    ///
    /// 原生宿主在每条输入消息与每次任务交付后自动调用；headless 驱动在
    /// 派发事件后调用。来源窗口在结算前关闭时请求被静默丢弃；其余错误
    /// 继续应用后续动作，再返回第一个错误。可由诊断承载的契约失败同时写入
    /// [`RuntimeDiagnostic::WindowRequestFailed`]（确认窗口缺失时为
    /// [`RuntimeDiagnostic::CloseConfirmationNotShown`]）；关闭回复按实际
    /// 发生故障的窗口归属，组内确认窗口的 cleanup 失败记到确认窗口，
    /// Deny 回复的焦点恢复失败记到父窗口（两条同时失败时各自记录一次）。
    /// 宿主据此继续消息循环而不是结束会话。关闭处理器可能在结算中要求
    /// 显示确认窗口，因此 Confirm 的 request_close 内部也会结算这些 show
    /// 请求。
    pub fn apply_window_requests(&mut self) -> Result<usize, WindowError> {
        let replies = std::mem::take(&mut self.state.borrow_mut().close_replies);
        let mut applied = 0;
        let mut first_error = None;
        for reply in replies {
            match self.apply_close_reply(reply) {
                Ok(()) => applied += 1,
                Err(failure) => {
                    if matches!(failure.error, WindowError::Stale) {
                        continue;
                    }
                    self.record_request_failure(Some(failure.window), &failure.error);
                    first_error.get_or_insert(failure.error);
                }
            }
        }
        let settled = self.settle_show_requests(true);
        applied += settled.applied;
        if let Some(error) = settled.first_error {
            first_error.get_or_insert(error);
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(applied),
        }
    }

    pub(super) fn apply_close_reply(
        &mut self,
        reply: CloseReplyRequest,
    ) -> Result<(), CloseFailure> {
        let parent = reply.request.parent.key();
        let valid = {
            let state = self.state.borrow();
            state
                .close_epochs
                .get(reply.request.parent.key)
                .is_some_and(|epoch| {
                    epoch.id == reply.request.epoch
                        && epoch.parent == reply.request.parent
                        && epoch.reply == Some(reply.reply)
                })
        };
        if !valid {
            return Err(CloseFailure::at(parent, WindowError::Stale));
        }
        match reply.reply {
            CloseReply::Allow => self.release_close_group(parent),
            CloseReply::Deny => self.deny_close(reply.request.parent),
        }
    }

    /// 结算排队窗口请求；`record_failures` 为假时，非 `Close` 失败由调用方的
    /// 关闭入口统一记录。
    ///
    /// `Close` 动作的失败一律不在这里记录：`request_close_from` 已经把它记到
    /// 实际关闭失败的窗口（可能是关闭处理器里嵌套的另一扇窗口）。判断依据
    /// 是动作而不是错误变体——确认窗口的挂载失败是 `Mount`，但仍是那次关闭
    /// 请求的失败。
    pub(super) fn settle_show_requests(&mut self, record_failures: bool) -> SettledWindowRequests {
        let requests = std::mem::take(&mut self.state.borrow_mut().window_requests);
        let mut applied = 0;
        let mut first_error = None;
        let mut first_non_close_error = None;
        for request in requests {
            let action = request.action;
            let window = match action {
                WindowAction::Show(key) => key,
                WindowAction::Hide | WindowAction::Close => request.from.key(),
            };
            match self.apply_window_request(request) {
                Ok(()) => applied += 1,
                Err(WindowError::Stale) => {}
                Err(error) => {
                    // 关闭协议的失败由 `request_close_from` 的入口统一记录；
                    // 在这里再记一次会让同一次失败出现两条诊断。
                    if !matches!(action, WindowAction::Close) {
                        first_non_close_error.get_or_insert_with(|| error.clone());
                        if record_failures {
                            self.record_request_failure(Some(window), &error);
                        }
                    }
                    first_error.get_or_insert(error);
                }
            }
        }
        SettledWindowRequests {
            applied,
            first_error,
            first_non_close_error,
        }
    }

    pub(super) fn apply_window_request(
        &mut self,
        request: WindowRequest,
    ) -> Result<(), WindowError> {
        let source_live = self.state.borrow().window_live_in_tree(request.from);
        if !source_live {
            return Err(WindowError::Stale);
        }
        match request.action {
            WindowAction::Show(key) => self.show(key).map(|_| ()),
            WindowAction::Hide => self.hide(request.from),
            WindowAction::Close => self.request_close_from(
                request.from,
                request.close_source.unwrap_or(CloseSource::Programmatic),
            ),
        }
    }

    /// 创建 pending epoch、挂起父窗口输入并调用注册的 close handler。
    ///
    /// handler 通过 `request_show` 显示目录声明的确认窗口；这里立即结算这些
    /// show 请求并验证确认窗口可见，失败时绝不回退为 Allow。
    pub(super) fn begin_confirm_close(
        &mut self,
        window: WindowCtx,
        source: CloseSource,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        let at_window = |error| CloseFailure::at(window.key(), error);
        context::install(&state, || {
            // 关闭入口只报告本次调用产生的错误。其它操作（例如失败的结构
            // 刷新）留下的 fault/write/creation 旁路必须先清掉，否则一次
            // 干净的关闭会被陈旧拒绝误判为失败，确认窗口永远不出现。
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            let handler = self
                .state
                .borrow()
                .close_handlers
                .get(window.key)
                .cloned()
                .ok_or_else(|| at_window(WindowError::Close(CloseError::MissingHandler)))?;
            let confirmation = self
                .state
                .borrow()
                .confirmation_window(window.key)
                .ok_or_else(|| {
                    at_window(WindowError::Close(CloseError::ConfirmationNotDeclared))
                })?;
            let stale = self.state.borrow().window_ctx(confirmation);
            if let Some(stale) = stale {
                // 陈旧确认窗口的 cleanup 故障属于那扇窗口；其余关闭协议
                // 失败描述的是这次关闭请求，归到发起关闭的窗口。
                self.close_window(stale)
                    .map_err(|error| CloseFailure::at(confirmation, error))?;
            }

            let request = {
                let mut state = self.state.borrow_mut();
                let epoch = state.next_close_epoch;
                state.next_close_epoch += 1;
                let focus = state
                    .focused_in(TreeSlot::Window(window.key))
                    .map(|element| state.elements[element].id);
                state.insert_close_epoch(
                    window.key,
                    CloseEpoch {
                        id: epoch,
                        parent: window,
                        confirmation,
                        focus,
                        reply: None,
                    },
                );
                CloseRequest::new(state.id, window, epoch)
            };
            let queued_before = self.state.borrow().window_requests.len();
            let outcome = self.invoke_close_handler(
                window,
                &handler,
                CloseEvent::new(request, source),
                queued_before,
            );
            // 关闭处理器里的隐式创建被拒绝：窗口保持打开，错误由关闭调用方读取。
            // 同时取走并发的 Context/Write 错误：关闭入口只有单一 typed 错误
            // 通道，不能把其余错误留给之后无关的刷新。无论处理器正常返回还是
            // panic，都先取走三类旁路：panic 分支同样不能把它们留在 State。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(error) => {
                    // 关闭 turn 已把处理器的创建拒绝与 Context/Write 旁路
                    // 并入 `HandlerPanicked.report`（panic 分支连收尾残留也
                    // 会折叠），这里在现有路径上必然为空。防御性地逐条暂存
                    // 而不是丢弃：关闭入口运行在既有 turn 内（owned=false）
                    // 时记录会带外层 turn 的 epoch；关闭 turn 已结束时记录为
                    // epoch 0，由下一次普通 turn 报告。两种结果都比一次关闭
                    // 错误静默吞掉同轮 typed 失败更可诊断。
                    if let Some(creation) = creation {
                        with_state(|state| {
                            state.record_pending_mount_error(MountError::Creation(creation));
                        });
                    }
                    if let Some(fault) = fault {
                        with_state(|state| {
                            state.record_pending_mount_error(State::context_error(fault));
                        });
                    }
                    if let Some(error) = write_error {
                        with_state(|state| {
                            state.record_pending_mount_error(MountError::Write(error));
                        });
                    }
                    return Err(at_window(error));
                }
            };
            if let Some(error) = creation {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Creation(error),
                );
                return Err(at_window(error));
            }
            if let Some(fault) = fault {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Mount(State::context_error(fault)),
                );
                return Err(at_window(error));
            }
            if let Some(error) = write_error {
                let error = self.reject_close_handler(
                    window.key,
                    queued_before,
                    WindowError::Mount(MountError::Write(error)),
                );
                return Err(at_window(error));
            }

            // 显式 `request.allow()/deny()` 优先于返回值；关闭 turn 内排队的
            // 确认窗口 show 随决定一起失效。
            if let Some(reply) = self.take_handler_reply(window, request, confirmation) {
                return match reply {
                    CloseReply::Allow => self.release_close_group(window.key),
                    CloseReply::Deny => self.deny_close(window),
                };
            }

            match outcome {
                CloseOutcome::Allow => {
                    self.discard_confirmation_requests(confirmation);
                    self.release_close_group(window.key)
                }
                CloseOutcome::Deny => {
                    self.discard_confirmation_requests(confirmation);
                    self.deny_close(window)
                }
                CloseOutcome::Pending => {
                    // 结算关闭 turn 内排队的请求。`Close` 动作的失败已经由
                    // 自己的 `request_close_from` 入口记录；只有非关闭动作的
                    // 失败还需要父窗口承担，并由外层入口再记录一次。
                    let settled = self.settle_show_requests(false);
                    let shown = with_state(|state| state.window_is_visible(confirmation));
                    if let Some(error) = settled.first_non_close_error {
                        self.abort_close_epoch(window.key, queued_before);
                        self.close_visible_confirmation(confirmation);
                        return Err(at_window(error));
                    }
                    if !shown {
                        // Pending 但没有可见确认窗口：fail closed，按 Deny 结算。
                        // 嵌套关闭的失败不能解释父窗口为什么失败关闭；父窗口
                        // 自己的失败是声明的确认窗口没有出现。
                        self.deny_close(window)?;
                        return Err(at_window(WindowError::Close(
                            CloseError::ConfirmationNotShown,
                        )));
                    }
                    Ok(())
                }
            }
        })
    }

    /// 处理器契约错误拒绝关闭时撤销 epoch，并 flush 已提交的写入。
    ///
    /// 关闭协议错误不改变已提交模型：处理器在拒绝前完成的 Store/Signal 写入
    /// 仍要在同一个关闭 turn 内结算，不能因为返回值是 `Err` 就留到下一次
    /// 无关刷新。flush 自身的失败不覆盖关闭协议的主错误，并且**故意不再
    /// 上报**：关闭入口只有单一 typed 错误通道，调用方已经拿到 handler 的
    /// 拒绝；被丢弃的 flush 错误不写回全局通道，也不污染下一次刷新。
    pub(super) fn reject_close_handler(
        &mut self,
        key: &'static str,
        queued_before: usize,
        error: WindowError,
    ) -> WindowError {
        self.abort_close_epoch(key, queued_before);
        let _ = self.finish_command();
        error
    }

    /// 丢弃 handler 为确认窗口排队的 show；已经显式回复时不再打开它。
    pub(super) fn discard_confirmation_requests(&mut self, confirmation: &'static str) {
        with_state(|state| {
            state.window_requests.retain(
                |queued| !matches!(queued.action, WindowAction::Show(key) if key == confirmation),
            );
        });
    }

    /// 在 Event 阶段调用 close handler；panic 时撤销 epoch 并报告失败。
    ///
    /// panic 前的已提交写入仍在这个关闭 turn 内 flush。关闭处理器没有
    /// `HandlerOutcome` 通道，panic 仍以 [`CloseError::HandlerPanicked`]
    /// 作为入口错误；该错误的 `report` 携带同一个 panic 与本次收尾的
    /// typed 错误，顺序固定为：panic → 处理器创建拒绝 → 处理器 Context →
    /// 处理器 Write → 处理器预算 → 首个 flush 失败 → 收尾残留 Context →
    /// 收尾残留 Write → 收尾暂存的焦点/blur 处理器结果与创建拒绝 →
    /// 结构写入标记 → 绑定 fault → cleanup panic → 多树其余失败 → 收尾
    /// 预算。`changed` 与普通 turn 一样按已提交帧与处理器写入证据判定。
    /// 关闭入口运行在既有 turn 内时，处理器创建拒绝与处理器预算留给外层
    /// turn，Context/Write 经收尾通道进入本报告。
    pub(super) fn invoke_close_handler(
        &mut self,
        window: WindowCtx,
        handler: &CloseHandler,
        event: CloseEvent,
        queued_before: usize,
    ) -> Result<CloseOutcome, WindowError> {
        let frames = CommittedFrameBaseline::capture();
        let writes_before = with_state(State::write_witness);
        let budget_before = with_state(|state| state.turn.budget_exceeded);
        // 关闭处理器运行在 Event 阶段；guard 在 panic 展开时也恢复进入前的
        // 阶段。这里不经过 `enter_event_phase`：那个入口还会清掉已记录的
        // fault/write 旁路，而本入口要保留处理器之前可能已经写入的通道。
        let outcome = {
            let _phase = PhaseGuard::enter(Phase::Event);
            catch_panic(|| handler(event))
        };
        match outcome {
            Ok(outcome) => Ok(outcome),
            Err(panic) => {
                self.abort_close_epoch(window.key, queued_before);
                // 处理器在 turn 作用域之外运行：`begin_turn` 会清空
                // `creation_error` 与预算标记，必须先取走处理器产生的
                // typed 旁路，否则隐式创建拒绝会被静默丢弃。fault/write
                // 先取走也能让收尾 flush 不被 `finish_command_without_ui`
                // 提前短路，保证 panic 前的写入照常提交。
                let owned = with_state(|state| !state.turn.active);
                let (creation, fault, write_error, exceeded) = if owned {
                    with_state(|state| {
                        (
                            state.creation_error.take(),
                            state.fault.take(),
                            state.write_error.take(),
                            // `begin_turn` 会清零预算标记，必须在这里取走；
                            // 只认本次处理器新设置的溢出。
                            !budget_before && std::mem::take(&mut state.turn.budget_exceeded),
                        )
                    })
                } else {
                    (None, None, None, false)
                };
                if owned {
                    with_state(State::begin_turn);
                }
                let mut report = TurnReport::default();
                report.push_error(TurnError::HandlerPanicked(panic.clone()));
                if owned {
                    if let Some(error) = creation {
                        report.push_error(TurnError::Creation(error));
                    }
                    if let Some(fault) = fault {
                        report.push_error(turn_error_from_mount(State::context_error(fault)));
                    }
                    if let Some(error) = write_error {
                        report.push_error(turn_error_from_mount(MountError::Write(error)));
                    }
                    if exceeded {
                        report.push_error(TurnError::BudgetExceeded(TurnBudget::DEFAULT));
                    }
                }
                let finish = self.finish_command_changed();
                let committed = finish.committed;
                if let Some(error) = finish.error {
                    report.push_error(turn_error_from_mount(error));
                    // 收尾的入口错误只取走 fault/write 中的一条（Context 优先），
                    // 失败的树刷新还会把次要 fault/write 写回 State。与普通焦点
                    // turn 相同，在同一报告里、且在 drain 组之前结算残留通道；
                    // 留给后续入口只会把同轮 typed 失败归到无关刷新/下一 turn。
                    self.report_residual_flush_errors(&mut report);
                }
                if owned {
                    // 只收走这个关闭 turn 的记录；公开刷新为下一次普通
                    // turn 暂存的 handler 错误不能被关闭错误认领。
                    let epoch = with_state(|state| state.turn.epoch);
                    self.drain_turn_state_for_epoch(&mut report, epoch);
                }
                let handler_wrote = with_state(State::write_witness) != writes_before;
                let diff = frames.diff_since(None);
                if diff.moved || (committed && handler_wrote) {
                    report.mark_changed();
                }
                Err(WindowError::Close(CloseError::HandlerPanicked {
                    window: window.key(),
                    panic,
                    report,
                }))
            }
        }
    }

    /// 取走处理器在调用期间排队的立即回复，并丢弃它要求显示的陈旧确认窗口。
    pub(super) fn take_handler_reply(
        &mut self,
        window: WindowCtx,
        request: CloseRequest,
        confirmation: &'static str,
    ) -> Option<CloseReply> {
        let reply = with_state(|state| {
            state
                .close_epochs
                .get(window.key)
                .and_then(|epoch| epoch.reply)
        })?;
        with_state(|state| {
            state.close_replies.retain(|queued| {
                queued.request.epoch != request.epoch || queued.request.parent != window
            });
            state.window_requests.retain(|queued| {
                !matches!(
                    queued.action,
                    WindowAction::Show(key) if key == confirmation
                )
            });
        });
        Some(reply)
    }

    pub(super) fn abort_close_epoch(&mut self, parent: &'static str, queued_before: usize) {
        with_state(|state| {
            let _ = state.take_close_epoch(parent);
            state.window_requests.truncate(queued_before);
        });
    }

    pub(super) fn close_visible_confirmation(&mut self, confirmation: &'static str) {
        let ctx = self.state.borrow().window_ctx(confirmation);
        if let Some(ctx) = ctx {
            let _ = self.close_window_now(ctx);
        }
    }

    /// Allow：确认窗口与父窗口作为一组释放。
    ///
    /// 两个窗口依次释放，cleanup panic 分别归到实际被释放的窗口；返回的
    /// 错误携带发生故障的窗口键，供入口按故障位置记录诊断。
    pub(super) fn release_close_group(&mut self, parent: &'static str) -> Result<(), CloseFailure> {
        self.with_diagnostic_window(parent, |runtime| runtime.release_close_group_inner(parent))
    }

    pub(super) fn release_close_group_inner(
        &mut self,
        parent: &'static str,
    ) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        context::install(&state, || {
            let epoch = with_state(|state| state.take_close_epoch(parent));
            let Some(epoch) = epoch else {
                return Err(CloseFailure::at(parent, WindowError::Stale));
            };
            let mut first_error = None;
            let confirmation = self.state.borrow().window_ctx(epoch.confirmation);
            if let Some(confirmation) = confirmation
                && let Err(error) = self.close_window_now(confirmation)
                && error != WindowError::Stale
            {
                first_error = Some(CloseFailure::at(epoch.confirmation, error));
            }
            let parent_ctx = self.state.borrow().window_ctx(parent);
            let parent_error = parent_ctx
                .and_then(|parent_ctx| self.close_window_now(parent_ctx).err())
                .map(|error| CloseFailure::at(parent, error));
            // 组合释放有两条错误通道但只有一个返回值：确认窗口的错误先发生，
            // 父窗口随后释放（不能因为确认错误跳过）。父窗口错误只在确认
            // 窗口干净时返回；两条都失败时不能把先发生的确认错误丢掉。
            match first_error.or(parent_error) {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }

    /// Deny：释放确认窗口、恢复父窗口输入，并尽量恢复挂起前的焦点。
    ///
    /// 释放确认窗口的诊断仍归确认窗口；其余诊断归到父窗口。返回的错误
    /// 携带发生故障的窗口键：确认窗口 cleanup 失败记到确认窗口，焦点恢复
    /// 失败记到父窗口。
    ///
    /// 两类故障可以同时发生：确认窗口的错误保持返回优先级，焦点恢复失败
    /// 不能因此消失——它在发生处直接记录为父窗口的诊断（入口只记录返回值
    /// 的故障窗口，不会重复记录）。
    pub(super) fn deny_close(&mut self, parent: WindowCtx) -> Result<(), CloseFailure> {
        self.with_diagnostic_window(parent.key(), |runtime| runtime.deny_close_inner(parent))
    }

    pub(super) fn deny_close_inner(&mut self, parent: WindowCtx) -> Result<(), CloseFailure> {
        let state = self.state.clone();
        context::install(&state, || {
            let epoch = with_state(|state| state.take_close_epoch(parent.key));
            let Some(epoch) = epoch else {
                return Err(CloseFailure::at(parent.key(), WindowError::Stale));
            };
            let mut first_error = None;
            let confirmation = self.state.borrow().window_ctx(epoch.confirmation);
            if let Some(confirmation) = confirmation
                && let Err(error) = self.close_window_now(confirmation)
                && error != WindowError::Stale
            {
                first_error = Some(CloseFailure::at(epoch.confirmation, error));
            }
            let still_live = self.state.borrow().window_ctx(parent.key).is_some();
            if still_live {
                with_state(|state| state.focused_window = Some(parent.key));
                if let Some(focus) = epoch.focus {
                    let target = with_state(|state| {
                        let element = state.element_slot(focus)?;
                        (state.element_is_mounted(element) && state.is_focusable(element))
                            .then_some(element)
                    });
                    if let Some(target) = target {
                        let tree = TreeSlot::Window(parent.key);
                        // 与 focus/blur/遍历入口相同的基线：恢复焦点同样会
                        // 派发 handler，刷新之前的失败不能把未发布的焦点留
                        // 在本地。
                        let baseline = self.focus_baseline(tree, Some(target));
                        if let Err(error) = self.move_focus(tree, Some(target)) {
                            // 焦点恢复失败不覆盖已发生的确认窗口关闭错误；确认
                            // 窗口错误优先返回时，焦点失败在这里直接记录为父
                            // 窗口诊断，不随被覆盖的返回值丢弃。入口只记录返回
                            // 值的故障窗口，两条失败各自恰好记录一次。
                            let failure = CloseFailure::at(
                                parent.key(),
                                WindowError::Mount(error.into_mount_error()),
                            );
                            if first_error.is_some() {
                                self.record_request_failure(Some(failure.window), &failure.error);
                            } else {
                                first_error = Some(failure);
                            }
                            self.restore_unpublished_focus(baseline);
                        }
                    }
                }
            }
            match first_error {
                Some(failure) => Err(failure),
                None => Ok(()),
            }
        })
    }

    /// 无条件释放一个 activation；调用方负责先结算 close epoch。
    ///
    /// 释放树与 owner 产生的 cleanup panic 归到这个窗口。
    pub(super) fn close_window_now(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        self.with_diagnostic_window(window.key(), |runtime| {
            runtime.close_window_now_inner(window)
        })
    }

    pub(super) fn close_window_now_inner(&mut self, window: WindowCtx) -> Result<(), WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            // cleanup 是本次关闭唯一合法的错误来源；先清掉无关操作留下的
            // 旁路，避免陈旧拒绝冒充 cleanup 失败（与 begin_confirm_close
            // 及 menu_state 的清场规则一致）。
            with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
            });
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            if with_state(|state| state.terminating_windows.contains(window.key)) {
                return Err(WindowError::State("the window is terminating"));
            }
            // 关闭决定已经生效：标记终止，在节点与 owner 仍存活时交付一次
            // WindowClosed，提交收尾，然后才释放节点、owner 与原生资源。
            with_state(|state| {
                state.terminating_windows.insert(window.key);
            });
            let failures =
                self.deliver_window_fact(TreeSlot::Window(window.key), WindowFactKind::Closed);
            self.record_fact_failures(failures);
            let tree = with_state(|state| {
                state
                    .modal_cache
                    .borrow_mut()
                    .remove(&TreeSlot::Window(window.key));
                state.trees.remove(&TreeSlot::Window(window.key))
            });
            let Some(MountedTree { mut nodes, .. }) = tree else {
                return Err(WindowError::Stale);
            };
            with_state(|state| {
                state.cancel_window(window.key, window.activation);
                state.release_pointer_tree(TreeSlot::Window(window.key));
                // 通知与结构已经收尾；同一目录键之后的打开是新 activation。
                state.terminating_windows.remove(window.key);
            });
            self.release_nodes(&mut nodes);
            let last_tree = with_state(|state| {
                state.dispose_owner(window.owner);
                state.drop_tree_binding_table(TreeSlot::Window(window.key));
                if state.focused_window == Some(window.key) {
                    state.focused_window = state.first_visible_window();
                }
                state.trees.is_empty()
            });
            if last_tree {
                // 最后一棵树已释放；关闭本身不是 flush，但之后没有绑定会
                // 再读删除帧。这里与无窗口入口一样结算延迟清理并丢弃已
                // 消费的提交日志，否则行历史会留到下一次挂载或 runtime 结束。
                self.settle_windowless_cleanup();
            }
            // cleanup 已随 owner 释放运行；其中被拒绝的创建回到关闭调用方。
            // 窗口此时已经关闭：并发的 Context/Write 错误也一并取走并返回，
            // 不能把它们留给之后无关的刷新。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Some(error) = creation {
                return Err(WindowError::Creation(error));
            }
            if let Some(fault) = fault {
                return Err(WindowError::Mount(State::context_error(fault)));
            }
            if let Some(error) = write_error {
                return Err(WindowError::Mount(MountError::Write(error)));
            }
            Ok(())
        })
    }

    /// 窗口 activation 是否仍然存活。
    ///
    /// 只校验 runtime、目录键、activation 与 owner 的同一性；隐藏窗口仍然
    /// 存活。这是不返回错误的查询，跨 Runtime 句柄同样只是返回 `false`。
    pub fn window_alive(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
    }

    /// 窗口仍然存活且处于可见状态。
    pub fn window_visible(&self, window: WindowCtx) -> bool {
        let state = self.state.borrow();
        window.runtime == state.id
            && state.window_is_live(window.key, window.activation, window.owner)
            && state.window_is_visible(window.key)
    }
}

impl RowWindow {
    /// 从 `first` 行开始挂载 `count` 行。
    pub const fn new(first: usize, count: usize) -> Self {
        Self { first, count }
    }

    /// 请求的起始行。
    pub const fn first(self) -> usize {
        self.first
    }

    /// 请求挂载的行数。
    pub const fn count(self) -> usize {
        self.count
    }
}

impl CloseFailure {
    pub(super) fn at(window: &'static str, error: WindowError) -> Self {
        Self { window, error }
    }
}

impl Runtime {
    /// 批量声明窗口化 `For` 的挂载窗口，一个原子结构 turn。
    ///
    /// `bands` 的每个键来自快照的 [`SnapshotRowBand::key`]，窗口目标由宿主从
    /// 行带几何和滚动偏移换算。批量先整体校验：任一行带不属于该窗口的已
    /// 提交树、不是声明了 `row-height` 的行带（[`WindowError::Stale`]），或
    /// 同一个行带出现两次（[`WindowError::DuplicateRowBand`]）时，整批请求
    /// 都不应用。
    ///
    /// 返回报告的 [`TurnReport::changed`] 为真当且仅当本 turn 推进了窗口树
    /// 的呈现版本：有行挂载/卸载、spacer 高度变化、焦点被清除或值绑定变化。
    /// 空批次和与当前请求完全相同的批次不刷新，返回 `changed == false`。
    ///
    /// 结构 turn 里任一行工厂失败时，本批改变过的请求全部回滚到调用前的
    /// 窗口；已经提交过窗口的行带逐个再刷新一次，把行搬回旧窗口。旧行本身
    /// 也挂不回去（同一个工厂故障持续）时，该行带的请求改为描述实际提交的
    /// 窗口，下一次普通刷新不会把行搬到宿主没有请求过的地方。错误以
    /// [`WindowError::Mount`] 返回，树保持最后一次可提交的结构，宿主可以
    /// 重试同一个批次。
    pub fn set_row_windows(
        &mut self,
        window: WindowCtx,
        bands: &[(u64, RowWindow)],
    ) -> Result<TurnReport, WindowError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(WindowError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(WindowError::Stale);
            }
            // 隐藏窗口与关闭挂起窗口不接受结构输入：隐藏/挂起期间卸载焦点
            // 行会销毁必须保留的本地编辑状态。
            if !with_state(|state| state.window_is_visible(window.key)) {
                return Err(WindowError::Hidden);
            }
            if with_state(|state| state.close_epochs.contains_key(window.key)) {
                return Err(WindowError::Suspended);
            }
            let key = TreeSlot::Window(window.key);
            // 1) 预校验全部行带：任何一条失败都不应用任何请求。活行带集合
            // 每次 turn 只遍历树一次，批量大小不影响校验成本。
            let live = with_state(|state| state.tree_band_keys(key));
            let mut seen = BTreeSet::new();
            for (band, _) in bands {
                if !seen.insert(*band) {
                    return Err(WindowError::DuplicateRowBand);
                }
                if !live.contains(band) {
                    return Err(WindowError::Stale);
                }
            }
            // 2) 只记录与当前请求不同的行带；请求本身不改 revision，只有
            // 刷新真的改变了呈现（行挂载/卸载、spacer 高度、值绑定）才由
            // 刷新路径标记 dirty。
            let mut changed_bands = BTreeSet::new();
            let mut previous = Vec::new();
            for (band, request) in bands {
                let current = with_state(|state| state.row_windows.get(band).copied());
                if current == Some(*request) {
                    continue;
                }
                changed_bands.insert(*band);
                previous.push((*band, current));
                with_state(|state| {
                    state.row_windows.insert(*band, *request);
                });
            }
            if changed_bands.is_empty() {
                return Ok(TurnReport::default());
            }
            // 3) 一个求值轮次消费整批请求。批标记只在这段调用内存活：
            // refresh_for 据此记录哪些行带已经提交，调用结束即清零。
            // 行窗口请求没有响应式来源；显式标脏对应的 For 触发。
            for band in &changed_bands {
                let payload = with_state(|state| state.for_payload_for_band(key, *band));
                if let Some(payload) = payload {
                    let node = with_state(|state| state.nodes.for_node(payload).node);
                    if let Some(tree_key) = with_state(|state| state.nodes.tree_of(node)) {
                        with_state(|state| state.mark_structure_node_dirty(tree_key, node));
                    }
                }
            }
            with_state(|state| {
                state.bump_refresh_round();
                state.row_window_batch = Some(RowWindowBatch {
                    bands: changed_bands,
                    applied: BTreeSet::new(),
                });
            });
            // 结构 turn 也需要 turn 作用域：绑定读取失败、cleanup panic 与
            // 多树 flush 的其余失败属于返回的报告，而不是留到下一次公开
            // 刷新才出现。
            //
            // 它同时是一个独立的 flush：fault 去重集合从空开始，并在本
            // turn 结算后取走。宿主滚动时每个帧都调用这里，沿用上一帧的
            // 集合会让同一 fault 在第二帧被当成重复而静默丢失。
            //
            // 本轮直接调用刷新路径而不是 `refresh_internal`，必须自己进入
            // `FlushScope`：工厂/memo 在结构阶段发起的 Store 写入不是处理器
            // 对文本编辑的响应。否则它们按 `in_flush = false` 记录，下一个
            // `begin_turn` 之前（同一 turn）的 `Runtime::refresh()` 会把它
            // 当成处理器写入推进编辑器尝试代数。
            let flush_pending = Rc::clone(&state.borrow().pending);
            let _flush_scope = FlushScope::enter(&flush_pending);
            with_state(|state| {
                state.read_faults.clear();
                state.begin_turn();
            });
            let result = self.refresh_tree_once(key);
            let batch = with_state(|state| state.row_window_batch.take());
            let batch = batch.unwrap_or_default();
            match result {
                Ok(changed) => {
                    let mut report = TurnReport {
                        changed,
                        ..TurnReport::default()
                    };
                    self.drain_turn_state(&mut report);
                    self.drain_structure_turn_faults(&mut report);
                    Ok(report)
                }
                Err(error) => {
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）。树刷新已经取走并暂存的创建
                    // 拒绝是应用契约违反，不能随被放弃的 turn 丢弃；先把它
                    // 转成 detached 记录，交给下一次普通 turn。修复步骤
                    // 自己产生的次要创建拒绝由 `refresh_values_once` 直接按
                    // detached 记录，不会落进这次改写。
                    with_state(State::detach_pending_creations);
                    // 原子回滚：恢复本批改变过的全部请求。行带已随 owner
                    // 释放时请求一并丢弃（它的 For 已不在树里），不能把
                    // 请求复活成没有归属的映射。
                    with_state(|state| {
                        for (band, previous) in previous {
                            if !state.tree_has_band(key, band) {
                                state.row_windows.remove(&band);
                                continue;
                            }
                            match previous {
                                Some(request) => {
                                    state.row_windows.insert(band, request);
                                }
                                None => {
                                    state.row_windows.remove(&band);
                                }
                            }
                        }
                    });
                    if !batch.applied.is_empty() {
                        // 失败前已有行带提交了新窗口：逐个把已提交的行带
                        // 刷回恢复后的旧请求。只刷新这些 For，不重跑整棵树，
                        // 避免再次撞上失败行或无关兄弟节点的错误。修复仍是
                        // 结构阶段：新行必须挂到本窗口的树，而不是根树。
                        let (previous_phase, previous_tree) = with_state(|state| {
                            let previous = (state.phase, state.building_tree);
                            // 修复刷新必须和完整刷新一样带上焦点身份：旧请求
                            // 可能只靠一行 grace 保留焦点行，去掉 grace 会把
                            // 它在回滚时卸载。
                            let focused = state.tree(key).and_then(|tree| tree.focused);
                            let focused_id = state.tree(key).and_then(|tree| tree.focused_id);
                            state.refresh_focus = focused;
                            state.refresh_focus_id = focused.zip(focused_id).map(|(_, id)| id);
                            state.phase = Phase::Binding;
                            state.building_tree = Some(key);
                            previous
                        });
                        for band in batch.applied {
                            // 每个行带一个新求值轮次：另一个行带的修复刷新
                            // 可能已经通过嵌套结构消费过这个 For，并把它的
                            // `structure_round` 记成当前轮；不换轮次会让本轮
                            // 自己的修复被跳过，请求与已提交窗口就此分叉。
                            with_state(State::bump_refresh_round);
                            let Some(payload) =
                                with_state(|state| state.for_payload_for_band(key, band))
                            else {
                                continue;
                            };
                            // 修复会求值用户结构（Show/嵌套 For 的触发）；
                            // 与完整刷新一样包在 panic 边界里，毒化 memo 等
                            // 用户代码不能穿过公开入口。修复失败按“旧结构
                            // 不可表示”处理。
                            let repaired = catch_panic(std::panic::AssertUnwindSafe(|| {
                                self.refresh_for(payload)
                            }));
                            if matches!(repaired, Ok(Ok(()))) {
                                continue;
                            }
                            // 旧行也挂不回去时，旧结构已经不可表示。让请求
                            // 映射描述实际提交的窗口，避免下一次普通刷新把
                            // 行悄悄搬到宿主没请求过的地方；原始错误仍然
                            // 返回给调用方。窗口跨度取最近提交的有效 count，
                            // 不能取 `order.len()`：静态行集里已删除的行不
                            // 挂载，但仍在窗口跨度内。
                            let committed = with_state(|state| {
                                let payload = state.for_payload_for_band(key, band)?;
                                let for_node = state.nodes.for_node(payload);
                                Some((for_node.first_row, for_node.window_count))
                            });
                            if let Some((first, count)) = committed {
                                with_state(|state| {
                                    state.row_windows.insert(band, RowWindow::new(first, count));
                                });
                            }
                        }
                        // 修复重挂的行没有已提交的绑定值；补一次值阶段，
                        // 动态文本与属性不会在失败帧后呈现为空。修复是失败
                        // 批次的恢复步骤，读失败不重复报告；但隐式创建拒绝
                        // 是应用契约违反，不能随恢复步骤丢弃——主错误是
                        // Creation 时在这里转成 detached；作为次要错误被
                        // `refresh_values_once` 暂存的 Creation 由它自己按
                        // detached 记录（同样留给下一次普通 turn）。
                        if let Err(MountError::Creation(error)) = self.refresh_values_once(key) {
                            with_state(|state| {
                                state.record_detached_mount_error(MountError::Creation(error));
                            });
                        }
                        with_state(|state| {
                            state.commit_tree_revision(key);
                            state.phase = previous_phase;
                            state.building_tree = previous_tree;
                            // 修复是失败 turn 的恢复步骤；它产生的读失败与
                            // 焦点丢弃不留给下一次普通刷新重复报告。
                            state.fault = None;
                            state.refresh_focus = None;
                            state.refresh_focus_id = None;
                            state.window_focus_dropped = None;
                        });
                    }
                    // 失败批次没有 TurnReport 通道（第一棵树的错误经
                    // WindowError::Mount 返回）；结束 turn 归属，不能把本批
                    // 的读失败/cleanup panic 留给下一次无关刷新。fault 集合
                    // 同样取走：这个 flush 已经结束，下一次刷新重新收集。
                    with_state(State::end_turn_scope);
                    with_state(|state| state.read_faults.clear());
                    Err(WindowError::Mount(error))
                }
            }
        })
    }

    /// [`Runtime::set_row_windows`] 的单带便捷形式；语义相同。
    ///
    /// `band` 来自快照的 [`SnapshotRowBand::key`]，`first`/`count` 是从行带
    /// 几何和滚动偏移换算出的目标区间。
    pub fn set_row_window(
        &mut self,
        window: WindowCtx,
        band: u64,
        first: usize,
        count: usize,
    ) -> Result<TurnReport, WindowError> {
        self.set_row_windows(window, &[(band, RowWindow::new(first, count))])
    }
}
