//! runtime `menu` 子模块。
//!
//! 菜单层：菜单模型与命令路由、命令处理器注册与启用状态。

use super::turn::*;
use super::*;

impl State {
    /// 在窗口 factory 中登记命令处理器；只接受该 activation 自己的 Setup。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_command_handler(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        handler: CommandHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "command handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if !self.menu_declares(window.key, id) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::Command(CommandError::UnknownCommand(id)));
        }
        let handlers = self.command_handlers.entry(window.key).or_default();
        if handlers.contains_key(id) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::Command(CommandError::AlreadyRegistered(id)));
        }
        handlers.insert(id, handler);
        Ok(())
    }

    /// 在窗口 factory 中登记只读菜单状态回调；每个 activation 一次。
    ///
    /// 拒绝路径的处理器析构规则同 [`State::register_close_handler`]。
    pub(crate) fn register_menu_state_handler(
        &mut self,
        window: WindowCtx,
        handler: MenuStateHandler,
    ) -> Result<(), WindowError> {
        if let Err(error) = self.ensure_factory_registration(
            window,
            "menu state handlers must be registered during the window factory",
        ) {
            self.defer_value_drop(Some(handler));
            return Err(error);
        }
        if self.menu_state_handlers.contains_key(window.key) {
            self.defer_value_drop(Some(handler));
            return Err(WindowError::State(
                "a menu state handler is already registered for this activation",
            ));
        }
        self.menu_state_handlers.insert(window.key, handler);
        Ok(())
    }

    /// 菜单声明但既没有窗口处理器也没有应用级处理器的第一个命令 id。
    ///
    /// 打开窗口前必须为空。应用级处理器可以被多个窗口的菜单共享，因此声明
    /// 项不要求在 factory 里重复注册。
    pub(crate) fn missing_command_handler(&self, key: &'static str) -> Option<&'static str> {
        let entry = self.catalog.get(key)?;
        let handlers = self.command_handlers.get(key);
        entry
            .menu
            .iter()
            .chain(entry.context_menu.iter())
            .flat_map(MenuSpec::command_ids)
            .find(|id| {
                !self.app_command_handlers.contains_key(id)
                    && handlers.is_none_or(|handlers| !handlers.contains_key(id))
            })
    }

    /// 窗口的菜单栏或上下文菜单是否声明了这个命令 id。
    pub(crate) fn menu_declares(&self, key: &'static str, id: &str) -> bool {
        self.catalog.get(key).is_some_and(|entry| {
            entry
                .menu
                .iter()
                .chain(entry.context_menu.iter())
                .any(|menu| menu.contains_command(id))
        })
    }

    /// 当前 activation 注册的命令处理器。
    pub(crate) fn command_handler(&self, key: &'static str, id: &str) -> Option<CommandHandler> {
        self.command_handlers
            .get(key)
            .and_then(|handlers| handlers.get(id))
            .cloned()
    }

    /// 应用级命令处理器；窗口关闭不影响它。
    pub(crate) fn app_command_handler(&self, id: &str) -> Option<CommandHandler> {
        self.app_command_handlers.get(id).cloned()
    }
}

impl Runtime {
    /// 窗口目录声明的静态菜单；没有菜单、窗口已关闭或属于另一个 Runtime 时为 `None`。
    ///
    /// 原生宿主在创建 HWND 时读取这份声明；菜单命令仍经运行时命令路径派发。
    pub fn window_menu(&self, window: WindowCtx) -> Option<MenuSpec> {
        if !self.window_alive(window) {
            return None;
        }
        let state = self.state.borrow();
        state.catalog.get(window.key)?.menu.clone()
    }

    /// 窗口声明的窗口级上下文菜单；没有声明、窗口已关闭或属于另一个 Runtime
    /// 时为 `None`。菜单在打开时由宿主构建，命令仍经运行时命令路径派发。
    pub fn window_context_menu(&self, window: WindowCtx) -> Option<MenuSpec> {
        if !self.window_alive(window) {
            return None;
        }
        let state = self.state.borrow();
        state.catalog.get(window.key)?.context_menu.clone()
    }

    /// 构建一个文本输入的编辑菜单。
    ///
    /// 菜单项使用 [`TextMenuCommand`] 的稳定 id；宿主或组件展示后把选择
    /// 交给 [`Runtime::text_menu_command`]（撤销、重做、全选）或宿主自己的
    /// 剪贴板能力（剪切、复制、粘贴）。启用状态来自已提交的编辑器状态：
    /// 只读输入禁用撤销/重做/剪切/粘贴；密码输入禁用剪切/复制以保护明文；
    /// 空 selection 禁用剪切/复制，空值禁用全选。
    ///
    /// # Errors
    ///
    /// 目标不是仍挂载的文本输入时返回 [`DispatchError::WrongKind`]；自身
    /// 或祖先禁用时返回 [`DispatchError::Rejected`]。
    pub fn text_menu(&self, node: NodeId) -> Result<MenuSpec, DispatchError> {
        let state = self.state.borrow();
        let element = state.element_for_node(node)?;
        if state.element_tag(element) != "text-input" {
            return Err(DispatchError::WrongKind {
                node,
                operation: NodeOperation::ContextMenu,
            });
        }
        if state.element_effectively_disabled(element) {
            return Err(DispatchError::Rejected {
                node,
                operation: NodeOperation::ContextMenu,
                reason: "disabled text inputs have no edit menu",
            });
        }
        let LocalState::TextInput(editor) = state.element_local(element) else {
            return Err(DispatchError::WrongKind {
                node,
                operation: NodeOperation::ContextMenu,
            });
        };
        let read_only = editor.config.read_only;
        let password = state
            .element_attr_bool(element, "password")
            .unwrap_or(false);
        let has_selection = editor.selection.is_some_and(|(start, end)| start != end);
        let command = |command: TextMenuCommand, enabled: bool| {
            MenuCommand::new(command.id(), command.label()).enabled(enabled)
        };
        Ok(MenuSpec::new()
            .item(command(
                TextMenuCommand::Undo,
                !read_only && editor.history.can_undo(),
            ))
            .item(command(
                TextMenuCommand::Redo,
                !read_only && editor.history.can_redo(),
            ))
            .separator()
            .item(command(
                TextMenuCommand::Cut,
                !read_only && !password && has_selection,
            ))
            .item(command(TextMenuCommand::Copy, !password && has_selection))
            .item(command(TextMenuCommand::Paste, !read_only))
            .separator()
            .item(command(
                TextMenuCommand::SelectAll,
                !editor.value.is_empty(),
            )))
    }

    /// 运行一个内建文本菜单命令。
    ///
    /// 撤销、重做与全选与直接原语完全一致；剪切、复制、粘贴是宿主剪贴板
    /// 能力，runtime 返回 [`DispatchError::Rejected`]。菜单展示方应先按
    /// [`Runtime::text_menu`] 的启用状态过滤，本入口仍独立校验目标。
    pub fn text_menu_command(
        &mut self,
        node: NodeId,
        command: TextMenuCommand,
    ) -> Result<TurnReport, DispatchError> {
        match command {
            TextMenuCommand::Undo => self.undo_node(node),
            TextMenuCommand::Redo => self.redo_node(node),
            TextMenuCommand::SelectAll => self.select_all_node(node),
            TextMenuCommand::Cut | TextMenuCommand::Copy | TextMenuCommand::Paste => {
                Err(DispatchError::Rejected {
                    node,
                    operation: NodeOperation::ContextMenu,
                    reason: "clipboard commands are host capabilities",
                })
            }
        }
    }

    /// 在只读作用域内求值窗口的菜单状态回调。
    ///
    /// 没有注册回调时返回 `Ok(None)`，宿主使用命令的声明默认状态。回调内的
    /// Signal 写与 Store 事务被拒绝并作为 typed error 返回，模型保持已提交值；
    /// 回调 panic 被 contain。宿主在 `WM_INITMENU`/`WM_INITMENUPOPUP` 与命令
    /// 派发前调用。
    ///
    /// 回调可能同时记录创建拒绝、Context fault 与写入错误；本入口只有一个
    /// typed 错误通道，按 **Creation → Context → Write** 的优先级返回，其余
    /// 错误在本次调用内消费，不会留给之后无关的 turn/刷新。（flush 的入口
    /// 主错误优先级是 StructureWriteRejected → Context → Write → Creation，
    /// 并把其余错误以 typed 记录并入本轮报告；两者都不静默丢弃并发错误。）
    pub fn menu_state(
        &self,
        window: WindowCtx,
        command: &MenuCommand,
    ) -> Result<Option<MenuCommandState>, MenuStateError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(MenuStateError::WrongRuntime);
        }
        let handler = {
            let state = state.borrow();
            if !state.window_is_live(window.key, window.activation, window.owner) {
                return Err(MenuStateError::Stale);
            }
            state.menu_state_handlers.get(window.key).cloned()
        };
        let Some(handler) = handler else {
            return Ok(None);
        };
        context::install(&state, || {
            let previous_phase = with_state(|state| {
                state.fault = None;
                state.write_error = None;
                state.creation_error = None;
                state.read_only += 1;
                state.phase
            });
            let outcome = catch_panic(|| handler(command));
            with_state(|state| {
                state.phase = previous_phase;
                state.read_only = state.read_only.saturating_sub(1);
            });
            let value = match outcome {
                Ok(value) => value,
                Err(panic) => {
                    // 展开前记录的部分 fault 不属于任何调用方，丢弃后再报告 panic。
                    with_state(|state| {
                        state.fault = None;
                        state.write_error = None;
                        state.creation_error = None;
                    });
                    return Err(MenuStateError::HandlerPanicked(panic));
                }
            };
            // 回调可能同时记录创建拒绝、上下文 fault 与写入错误；一次
            // 回调只能返回一个 typed 错误，但三类都必须取走，不能把并发
            // 错误留给后续无关的 turn/刷新。Creation 优先，因为它说明回调
            // 违反了创建契约；其余错误已消费。
            let (creation, fault, write_error) = with_state(|state| {
                (
                    state.creation_error.take(),
                    state.fault.take(),
                    state.write_error.take(),
                )
            });
            if let Some(error) = creation {
                return Err(MenuStateError::Creation(error));
            }
            if let Some(fault) = fault {
                return Err(MenuStateError::Context {
                    operation: fault.operation,
                    phase: fault.phase,
                });
            }
            if let Some(error) = write_error {
                return Err(MenuStateError::Write(error));
            }
            Ok(Some(value))
        })
    }

    /// 注册应用级命令处理器；必须在运行时打开窗口或挂载根树之前调用。
    ///
    /// 应用级处理器不依赖 activation，窗口全部关闭后仍可派发。托盘与共享
    /// 动作使用 [`Runtime::dispatch_app_command`]；窗口目标派发只在窗口没有
    /// 注册同一 id 时回退到这里。返回 `()`、`Result<(), E>` 或
    /// [`HandlerOutcome`]；`Err` 与 panic 进入派发返回的 `TurnReport::errors`。
    /// 重复 id 与启动后注册都返回 typed error，不覆盖已有处理器。
    pub fn on_app_command<R>(
        &mut self,
        id: &'static str,
        mut handler: impl FnMut(&mut CommandEvent) -> R + 'static,
    ) -> Result<(), CommandError>
    where
        R: zenui_view::IntoHandlerOutcome,
    {
        let mut state = self.state.borrow_mut();
        if state.runtime_started() {
            return Err(CommandError::RegistrationClosed);
        }
        if state.app_command_handlers.contains_key(id) {
            return Err(CommandError::AlreadyRegistered(id));
        }
        state.app_command_handlers.insert(
            id,
            Rc::new(std::cell::RefCell::new(Box::new(
                move |event: &mut CommandEvent| handler(event).into_handler_outcome(),
            ))),
        );
        Ok(())
    }

    /// 通过窗口的静态菜单派发一个命令。
    ///
    /// 菜单栏、快捷键、上下文菜单与辅助技术共用这条路径。处理器在
    /// `Phase::Event` 中恰好运行一次，可以写 Store/Signals 并排队窗口请求；
    /// 窗口已关闭、隐藏、等待关闭确认或属于另一个 Runtime 时返回 typed
    /// error。处理器返回的 `Err` 与 panic 不成为入口错误：它们和 flush 失败
    /// 一起进入返回的 [`TurnReport::errors`]，已提交写入保留。
    ///
    /// 窗口没有为 `id` 注册处理器时回退到应用级处理器，事件暴露目标窗口。
    /// `CommandSource::Tray` 从不运行窗口处理器，只查找应用级处理器。
    ///
    /// `changed` 与 `reveal` 按 turn 开始时的已提交影子与收尾之后比较全部树：
    /// 收尾或排队 Intent 发布早先失败 turn 保留的帧同样置位，等值提交与快照
    /// 不可见的状态不置位。命令没有单一目标树，显露标志合并所有受影响的树。
    pub fn dispatch_command(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
    ) -> Result<TurnReport, CommandError> {
        self.dispatch_command_on(window, id, source, None)
    }

    /// 与 [`Runtime::dispatch_command`] 相同，并携带可选的上下文目标节点。
    ///
    /// `target` 必须是这个窗口里仍然存活的 Node ID；菜单栏与快捷键通常不传
    /// 目标，上下文菜单与辅助动作用它表达被操作的元素。
    pub fn dispatch_command_on(
        &mut self,
        window: WindowCtx,
        id: &'static str,
        source: CommandSource,
        target: Option<NodeId>,
    ) -> Result<TurnReport, CommandError> {
        let state = self.state.clone();
        if window.runtime != state.borrow().id {
            return Err(CommandError::WrongRuntime);
        }
        context::install(&state, || {
            if !with_state(|state| state.window_live_in_tree(window)) {
                return Err(CommandError::Stale);
            }
            let window_handler = with_state(|state| state.command_handler(window.key, id));
            let app_handler = with_state(|state| state.app_command_handler(id));
            // 托盘动作不归任何 activation 所有；窗口来源先用自己的 activation
            // 处理器，只有它没有注册同一 id 时才回退到应用级表。
            let (handler, from_app) = if source == CommandSource::Tray {
                (app_handler.ok_or(CommandError::MissingHandler(id))?, true)
            } else if let Some(handler) = window_handler {
                (handler, false)
            } else if let Some(handler) = app_handler {
                (handler, true)
            } else if with_state(|state| state.menu_declares(window.key, id)) {
                return Err(CommandError::MissingHandler(id));
            } else {
                return Err(CommandError::UnknownCommand(id));
            };
            if source != CommandSource::Tray {
                if !with_state(|state| state.window_is_visible(window.key)) {
                    return Err(CommandError::Hidden);
                }
                if with_state(|state| state.close_epochs.contains_key(window.key)) {
                    return Err(CommandError::Suspended);
                }
            }
            if let Some(target) = target {
                let valid = with_state(|state| {
                    state.node_status(target) == NodeStatus::Live
                        && state
                            .element_slot(target)
                            .and_then(|element| state.tree_for_element(element))
                            == Some(TreeSlot::Window(window.key))
                });
                if !valid {
                    return Err(CommandError::InvalidTarget(target));
                }
            }

            let event = if from_app {
                CommandEvent::new(source, target).with_window(window)
            } else {
                CommandEvent::new(source, target)
            };
            self.run_command_handler(handler, event)
        })
    }

    /// 派发应用级命令；没有窗口时也能运行。
    ///
    /// 只查找应用级处理器，从不回退到窗口处理器。`target` 必须是存活的
    /// activation：另一个 Runtime 返回 [`CommandError::WrongRuntime`]，关闭或
    /// 被新一代替换的 activation 返回 [`CommandError::Stale`]，不运行处理器。
    /// 隐藏与等待关闭确认的窗口仍是合法目标，托盘可借此恢复或关闭窗口。
    ///
    /// 目标窗口通过 [`CommandEvent::window`] 暴露；处理器可以排队
    /// show/hide/close 请求，由 [`Runtime::apply_window_requests`] 结算。
    ///
    /// `changed` 与 `reveal` 与 [`Runtime::dispatch_command`] 相同，按已提交
    /// 影子比较全部树；没有挂载界面时的写入不产生帧，报告保持未改变。
    pub fn dispatch_app_command(
        &mut self,
        id: &'static str,
        source: CommandSource,
        target: Option<WindowCtx>,
    ) -> Result<TurnReport, CommandError> {
        let state = self.state.clone();
        if target.is_some_and(|target| target.runtime != state.borrow().id) {
            return Err(CommandError::WrongRuntime);
        }
        context::install(&state, || {
            if let Some(target) = target
                && !with_state(|state| {
                    state.window_is_live(target.key, target.activation, target.owner)
                })
            {
                return Err(CommandError::Stale);
            }
            let handler = with_state(|state| state.app_command_handler(id))
                .ok_or(CommandError::MissingHandler(id))?;
            self.run_command_handler(handler, CommandEvent::for_app(source, target))
        })
    }

    /// 在 Event 阶段运行一个处理器并提交结果；`Err` 与 panic 进入 turn 报告。
    pub(super) fn run_command_handler(
        &mut self,
        handler: CommandHandler,
        mut event: CommandEvent,
    ) -> Result<TurnReport, CommandError> {
        with_state(State::begin_turn);
        let _turn = TurnScopeGuard::adopt(Rc::clone(&self.state));
        let mut close_source = CloseSourceGuard::enter(CloseSource::Command);
        let _phase = self.enter_event_phase();
        // 窗口命令没有单一目标树：收尾与排队 Intent 可能发布任一树的保留
        // 帧并结算焦点，changed 与 reveal 都按 turn 开始时的已提交影子比较
        // 全部树。
        let frames = CommittedFrameBaseline::capture();
        let writes_before = with_state(State::write_witness);
        let revision_before = with_state(|state| state.next_tree_revision);
        let outcome = if self.charge_handler() {
            Ok(HandlerOutcome::Ok)
        } else {
            let mut handler = handler.borrow_mut();
            catch_panic(|| handler(&mut event))
        };
        // 收尾 drain 的排队 Intent 是独立 turn：关闭来源与阶段一样先恢复，
        // 不能把命令 handler 的来源继承给嵌套关闭请求。guard 在出口兜住
        // unwind；显式恢复后它不再覆盖收尾期间的设置。
        close_source.restore();
        // 回到 Idle 再收尾：本 turn 排队的 Intent 在收尾里按 FIFO 执行，
        // turn 内重入会被拒绝。
        with_state(|state| state.phase = Phase::Idle);
        let mut report = TurnReport::default();
        record_handler_outcome(outcome, &mut report);
        if self.tree_keys().is_empty() {
            if let Err(error) = self.finish_command_without_ui() {
                report.push_error(turn_error_from_mount(error));
            }
            self.drain_turn_state(&mut report);
            // 没有树时处理器同样可能排队 Intent（例如测试或宿主注入）；
            // 公开命令入口结束前按 FIFO 执行，目标失效按正常竞态忽略。
            self.drain_queued_intents(&mut report);
        } else {
            self.finish_turn_committed(&mut report);
        }
        let turn_committed = with_state(|state| state.next_tree_revision) != revision_before;
        let handler_wrote = with_state(State::write_witness) != writes_before;
        let diff = frames.diff_since_all();
        if diff.moved || (turn_committed && handler_wrote) {
            report.mark_changed();
        }
        report.merge_reveal(diff.reveal);
        Ok(report)
    }
}

impl CloseSourceGuard {
    pub(super) fn enter(source: CloseSource) -> Self {
        let previous = with_state(|state| {
            let previous = state.active_close_source;
            state.active_close_source = Some(source);
            previous
        });
        Self {
            previous,
            restored: false,
        }
    }

    pub(super) fn restore(&mut self) {
        if !self.restored {
            with_state(|state| state.active_close_source = self.previous);
            self.restored = true;
        }
    }
}

impl Drop for CloseSourceGuard {
    fn drop(&mut self) {
        self.restore();
    }
}
