//! 指针、键盘、快捷键与输入事件翻译。
//!
//! 负责鼠标按压/移动/离开与捕获、键盘默认动作、菜单快捷键遮蔽、IME 组合到
//! 运行时编辑的翻译、OLE 拖放消息路由，以及辅助技术动作在 UI 线程的应用。
//! 输入前只重建场景、不呈现，命中的是当前滚动偏移对应的几何。

use super::*;

use crate::host::gpu::PendingScene;

impl Host {
    /// 输入前把场景推进到最终状态：纯构建之后，在构建调用栈之外应用行窗口。
    pub(super) fn refresh_input_scene(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let Some(pending) = self.ensure_scene(window)? else {
            return Ok(());
        };
        self.settle_input_scene(window, pending)
    }

    /// 结算 [`Host::ensure_scene`] 返回的第一遍场景：应用行窗口并提交最终场景。
    pub(super) fn settle_input_scene(
        &mut self,
        window: &mut WindowHost,
        pending: PendingScene,
    ) -> Result<(), HostError> {
        let Some(mut snapshot) = window.last_snapshot.take() else {
            return Ok(());
        };
        let result = self.apply_row_windows(window, &mut snapshot, pending);
        match result {
            Ok(scene) => {
                window.snapshot_revision = self
                    .runtime
                    .presentation_revision_of(window.ctx)
                    .unwrap_or(window.snapshot_revision);
                commit_scene(self, window, &snapshot, scene);
                window.preserve_press_on_next_rebuild = false;
                window.last_snapshot = Some(snapshot);
                Ok(())
            }
            Err(error) => {
                // 失败的批量 turn 可能已经推进过 revision（提交后再回滚）：
                // 不把缓存标记成最新，下一次绘制会重新读取快照。
                window.last_snapshot = Some(snapshot);
                Err(error)
            }
        }
    }

    /// 一次左键按下：文本输入在按下时聚焦并放置 caret；按钮与复选框只记录
    /// 按住目标并捕获指针，激活发生在同一节点上松开时。
    ///
    /// `lparam` 是客户区物理像素坐标；场景几何是逻辑像素，按最近一次呈现的 scale 换算。
    pub(super) fn pointer_pressed(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        self.pointer_pressed_count(window, lparam, 1)
    }

    pub(super) fn pointer_pressed_count(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
        click_count: u8,
    ) -> Result<(), HostError> {
        window.click_count = click_count;
        window.pressed_hit = None;
        // 一次按下只保留本次解析的目标；提前返回的分支也需要清掉上一次
        // 双击目标，否则松开时会把它当作本次按压的目标。
        window.pressed_dblclick = None;
        // 一次指针按下只属于一个窗口；其它窗口的按压瞬态立即结束。
        self.clear_pressed_except(window.ctx.key());
        window.char_suppression = None;
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = pointer_point(lparam, scale);
        window.pointer = Some(point);
        window.paint_requested = true;

        // 覆盖层滚动条先于内容获得命中：拖动 thumb 或点击轨道只滚动，
        // 不移动焦点、不取消 IME 组合（ADR-0010：滚动永不提交或取消组合）。
        if let Some(bar) = window.scene.as_ref().and_then(Scene::scrollbar)
            && bar.hit(point)
        {
            window.hovered = None;
            window.pressed = None;
            return self.scrollbar_pressed(window, bar, point);
        }

        // 指针操作会移动焦点或 caret；先结束任何组合，避免 preedit 跟随到别处。
        self.cancel_compositions(window)?;
        let Some((node, visual, caret)) = window.scene.as_ref().and_then(|scene| {
            let node = scene.hit_test(point)?;
            let element = scene.node(node)?;
            Some((node, element.visual(), element.caret_index(point)))
        }) else {
            window.hovered = None;
            window.pressed = None;
            let report = self
                .runtime
                .blur_in(window.ctx)
                .map_err(HostError::WindowState)?;
            self.surface_report(Some(window.ctx.key()), &report);
            return Ok(());
        };

        // 禁用状态按整个元素路径判定；子元素不能因为自身没写 disabled 就激活。
        if self.runtime.node_effectively_disabled(node).unwrap_or(true) {
            window.hovered = None;
            window.pressed = None;
            return Ok(());
        }
        window.hovered = Some(node);
        window.pressed_hit = Some(node);

        // 按下与 headless 共用 Press Intent：最近可聚焦祖先获得焦点，text-input
        // 使用场景算出的字符偏移放置 caret；禁用目标不会走到这里。
        let press = self.runtime.dispatch_intent(Intent::press(node, caret));
        let reveal = press
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &press);
        ignore_expected_dispatch(press)?;

        if visual == Visual::TextInput {
            // 可见切片内的点击通常不需要移动；caret 落在视口外时由同一
            // 显露规则拉回。焦点与 caret 都没变时不做显露。
            window.reveal_requested |= reveal;
        }
        // 按压目标是路由后的最近 click 元素，而不是命中的内层子节点；
        // 松开时在同一目标上才激活。双击目标单独解析：只有 on:dblclick
        // 的普通元素没有 click 目标，但仍需要在松开时接收双击意图。
        window.pressed = self.runtime.click_target(node).ok().flatten();
        window.pressed_dblclick = self.runtime.dblclick_target(node).ok().flatten();
        if window.pressed.is_some() || window.pressed_dblclick.is_some() {
            // 捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
            // 在禁止重入的窗口里调用 SetCapture。
            // 安全：捕获指针，拖动离开后的松开仍回到本窗口，但不再激活。
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
        }
        Ok(())
    }

    /// 指针移动：更新悬停目标；按住时离开原目标会清除按住状态。
    pub(super) fn pointer_moved(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = pointer_point(lparam, scale);
        window.pointer = Some(point);
        self.arm_leave_tracking(window);
        if window.scrollbar_drag.is_some() {
            return self.drag_scrollbar(window, point);
        }

        let hovered = window
            .scene
            .as_ref()
            .and_then(|scene| hover_at(scene, point))
            .filter(|node| {
                !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
            });
        let mut changed = hovered != window.hovered;
        window.hovered = hovered;
        // 按压目标是路由后的祖先；指针仍在同一目标的子树内时保持按住。
        if window.pressed.is_some()
            && hovered.and_then(|hit| self.runtime.click_target(hit).ok().flatten())
                != window.pressed
        {
            window.pressed = None;
            changed = true;
        }
        // 双击目标按同一规则结束：拖离后松开不能跨目标触发 on:dblclick。
        if window.pressed_dblclick.is_some()
            && hovered.and_then(|hit| self.runtime.dblclick_target(hit).ok().flatten())
                != window.pressed_dblclick
        {
            window.pressed_dblclick = None;
            changed = true;
        }
        if changed {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 指针离开客户区：清除悬停；按住目标由松开或捕获丢失结束。
    pub(super) fn pointer_left(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.tracking_leave = false;
        window.pointer = None;
        if window.hovered.take().is_some() {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 宿主当前是否接受这个窗口的指针、键盘或 UIA 输入。
    pub(super) fn window_accepts_host_input(&self, window: &WindowHost) -> bool {
        !window.close_requested && window.enabled && self.runtime.window_accepts_input(window.ctx)
    }

    /// 左键松开：只有仍命中同一个启用节点时才激活按钮或复选框。
    pub(super) fn pointer_released(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = pointer_point(lparam, scale);
        window.pointer = Some(point);
        if window.scrollbar_drag.take().is_some() {
            // 松开只结束拖动：不激活指针下的元素，也不改焦点。
            window.release_capture = true;
            window.hovered = window
                .scene
                .as_ref()
                .and_then(|scene| hover_at(scene, point));
            window.paint_requested = true;
            return Ok(());
        }
        // 先取走目标：松开后的捕获释放会同步送出 WM_CAPTURECHANGED，
        // 那条消息不能把这次松开要激活的目标一起清掉。
        let target = window.pressed.take();
        let dblclick_target = window.pressed_dblclick.take();
        let hit = window.pressed_hit.take();
        // 捕获释放在窗口过程借出宿主之后进行：`ReleaseCapture` 会同步送达
        // `WM_CAPTURECHANGED`，嵌套的 `with_host` 不能与外层 `&mut Host` 重叠。
        window.release_capture = true;
        window.paint_requested = true;
        let activated = target.is_some_and(|pressed| {
            !self
                .runtime
                .node_effectively_disabled(pressed)
                .unwrap_or(true)
                && window.scene.as_ref().is_some_and(|scene| {
                    scene.hit_test(point).is_some_and(|hit| {
                        self.runtime.click_target(hit).ok().flatten() == Some(pressed)
                    })
                })
        });
        if activated && let Some(node) = target {
            let hit = hit.unwrap_or(node);
            self.dispatch_click_release(window, hit, point)?;
        } else if target.is_none()
            && window.click_count >= 2
            && let Some(pressed) = dblclick_target
            && !self
                .runtime
                .node_effectively_disabled(pressed)
                .unwrap_or(true)
            && window.scene.as_ref().is_some_and(|scene| {
                scene.hit_test(point).is_some_and(|hit| {
                    self.runtime.dblclick_target(hit).ok().flatten() == Some(pressed)
                })
            })
        {
            // 只有 on:dblclick 的元素没有普通 click 目标：第二次按下的
            // 双击目标在这里接管同一条 count-2 意图，单击仍不派发。
            let hit = hit.unwrap_or(pressed);
            self.dispatch_click_release(window, hit, point)?;
        }

        window.hovered = window
            .scene
            .as_ref()
            .and_then(|scene| hover_at(scene, point))
            .filter(|node| {
                !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
            });
        Ok(())
    }

    /// 松开后的 click 派发：普通目标与双击兜底共用一条 count 意图。
    ///
    /// `hit` 保留原始命中节点，capture/bubble 仍沿完整路径运行；runtime 在
    /// turn 内按 `click_count` 决定是否追加 `on:dblclick`。
    pub(super) fn dispatch_click_release(
        &mut self,
        window: &mut WindowHost,
        hit: NodeId,
        point: Point,
    ) -> Result<(), HostError> {
        let report = self.runtime.dispatch_intent(Intent::click_detailed(
            hit,
            Some(zenui_runtime::Point::new(point.x, point.y)),
            Some(MouseButton::Primary),
            window.click_count,
            pointer_modifiers(),
        ));
        // 激活处理器可能卸载当前焦点并结算到新的可见目标；runtime 在
        // 这个 turn 里报告了焦点变化，宿主必须像其它输入一样申请显露。
        window.reveal_requested |= report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.click_count = 1;
        Ok(())
    }

    /// 捕获丢失（例如系统抢走指针）：按住状态与 thumb 拖动都不能残留。
    pub(super) fn capture_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let drag = window.scrollbar_drag.take().is_some();
        let pressed = window.pressed.take().is_some();
        window.pressed_dblclick = None;
        if pressed || drag {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 焦点丢失：清除按住瞬态、thumb 拖动与组合，并让下一帧不再绘制按下状态。
    pub(super) fn focus_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.char_suppression = None;
        let was_dragging = window.scrollbar_drag.take().is_some();
        let was_pressed = window.pressed.take().is_some();
        let was_dblclick = window.pressed_dblclick.take().is_some();
        if was_pressed || was_dblclick || was_dragging {
            window.release_capture = true;
        }
        let cancelled = self.cancel_compositions(window)?;
        if cancelled || was_pressed || was_dragging {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 目标消息窗口的快捷键表，以及本次按键是否必须让给编辑器或 IME。
    pub(super) fn accelerator_for(&self, message: &MSG) -> Option<(HACCEL, bool)> {
        let window = self
            .windows
            .values()
            .find(|window| window.hwnd() == message.hwnd)?;
        let accelerator = window.menu.as_ref()?.accelerator()?;
        Some((
            accelerator.handle(),
            self.accelerator_shadowed(window, message),
        ))
    }

    /// 进行中的 IME 组合、或聚焦输入的编辑保留键先于菜单快捷键。
    ///
    /// 组合可能比焦点活得更久，因此扫描全部文本输入；编辑保留键只在焦点仍是
    /// 文本输入时生效。
    pub(super) fn accelerator_shadowed(&self, window: &WindowHost, message: &MSG) -> bool {
        if message.message != WM_KEYDOWN && message.message != WM_SYSKEYDOWN {
            return false;
        }
        let Ok(snapshot) = self.runtime.presentation_of(window.ctx) else {
            return false;
        };
        let composing = any_composition(&snapshot);
        if !composing && focused_input(&snapshot).is_none() {
            return false;
        }
        // 安全：GetKeyState 只查询本线程最近一条键盘消息的修饰键状态。
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        accelerator_is_shadowed(VIRTUAL_KEY(message.wParam.0 as u16), control, composing)
    }

    /// 只在第一次进入客户区时请求一次 `WM_MOUSELEAVE`。
    pub(super) fn arm_leave_tracking(&mut self, window: &mut WindowHost) {
        // 原生隐藏的窗口没有真实光标；注册跟踪会让系统立即投递 leave。
        if window.tracking_leave || !window.native.shown {
            return;
        }
        let mut event = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: window.hwnd(),
            dwHoverTime: 0,
        };
        // 安全：结构由本地值初始化；失败时下一次移动会重试。
        if unsafe { TrackMouseEvent(&mut event) }.is_ok() {
            window.tracking_leave = true;
        }
    }

    /// 在窗口对应的 UI 线程上逐条执行 provider 排队的动作，并在每条之后结算请求。
    ///
    /// 每个动作都是独立 turn：处理器排队的窗口/会话请求先结算，下一条动作
    /// 才能看到隐藏、关闭或新内容。动作失败保留为宿主错误，但已应答的动作
    /// 不会被丢弃；报告内的 turn 错误转成可恢复诊断。
    pub(super) fn run_queued_accessibility_actions(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        while let Some(action) = self
            .windows
            .get_mut(key)
            .and_then(|window| window.accessibility.take_next_action())
        {
            let result = self.with_window(key, |host, window| {
                host.run_accessibility_action(window, action)
            });
            if let Err(error) = result {
                self.deferred_error.get_or_insert(error);
                break;
            }
            if let Err(error) = self.settle_requests() {
                self.deferred_error.get_or_insert(error);
                break;
            }
        }
        if let Err(error) = self.repaint_changed_windows() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 测试入口：按 FIFO 执行窗口队列，不结算窗口请求。
    #[cfg(test)]
    pub(super) fn run_accessibility_actions(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<(), HostError> {
        while let Some(action) = window.accessibility.take_next_action() {
            self.run_accessibility_action(window, action)?;
        }
        Ok(())
    }

    /// 执行一条辅助技术动作；Node 动作重验最新树，Scroll 先刷新输入场景。
    ///
    /// provider 已按调用时的树过滤过一次；这里重新读取运行时快照，覆盖排队期间
    /// 的卸载、禁用、隐藏与组合状态变化。被拒绝的动作是正常的竞态结果，不产生
    /// 宿主错误；Runtime 的命令路径还会再验证 Node ID 与窗口状态。
    pub(super) fn run_accessibility_action(
        &mut self,
        window: &mut WindowHost,
        action: ProviderAction,
    ) -> Result<(), HostError> {
        match action {
            ProviderAction::Scroll(request) => {
                if request.runtime != window.ctx.runtime_id()
                    || request.activation != window.ctx.activation_id()
                {
                    return Ok(());
                }
                // 前一条动作可能已经提交了行或尺寸变化；先按最新快照与
                // 行窗口重建输入场景，滚动才会使用新的内容范围。
                self.refresh_input_scene(window)?;
                self.apply_accessibility_scroll(window, request.command);
            }
            ProviderAction::Node(request) => {
                if !Self::action_is_current(window, &request) {
                    return Ok(());
                }
                // 隐藏、等待关闭确认或原生禁用的窗口拒绝所有写动作。
                if !self.window_accepts_host_input(window) {
                    return Ok(());
                }
                let node = request.action.node();
                // NodeId 必须来自本 runtime；旧窗口或其它 runtime 的目标按竞态丢弃。
                if node.runtime_id() != window.ctx.runtime_id() {
                    return Ok(());
                }
                let Ok(snapshot) = self.runtime.presentation_of(window.ctx) else {
                    return Ok(());
                };
                let Some(element) = snapshot.node(node) else {
                    return Ok(());
                };
                if element.disabled() {
                    return Ok(());
                }
                let dispatched = match request.action {
                    UiAction::Invoke { .. } => {
                        if !element.semantics().has_action(SnapshotAction::Click) {
                            return Ok(());
                        }
                        self.runtime.click_node(node)
                    }
                    UiAction::Toggle { .. } => {
                        let Some(checked) = element.toggle_state() else {
                            return Ok(());
                        };
                        if !element.semantics().has_action(SnapshotAction::Change) {
                            return Ok(());
                        }
                        self.runtime.change_node(node, !checked)
                    }
                    UiAction::ReplaceValue { text, .. } => {
                        // 组合中的输入可读但拒绝整体替换，也不取消组合。
                        let editable = element.semantics().has_action(SnapshotAction::Input)
                            && element
                                .edit()
                                .is_some_and(|edit| edit.composition().is_none());
                        if !editable {
                            return Ok(());
                        }
                        self.runtime.replace_text_node(node, &text)
                    }
                    UiAction::SetSelection { anchor, focus, .. } => {
                        let editable = element.semantics().has_action(SnapshotAction::Input)
                            && element
                                .edit()
                                .is_some_and(|edit| edit.composition().is_none());
                        if !editable {
                            return Ok(());
                        }
                        self.runtime.set_selection_node(node, anchor, focus)
                    }
                    UiAction::SetFocus { .. } => {
                        if !element.semantics().focusable()
                            || !accessibility::window_is_foreground(window.hwnd())
                        {
                            return Ok(());
                        }
                        self.runtime.focus_node(node)
                    }
                };
                match dispatched {
                    Ok(report) => {
                        // 无障碍动作也是用户输入：处理器结算的焦点或 caret 与服务端点击
                        // 同样需要显露。
                        window.reveal_requested |= report.reveal().needs_reveal();
                        for error in report.errors() {
                            self.note_window_diagnostic(
                                window.ctx.key(),
                                format!("accessibility action failed: {error}"),
                            );
                        }
                    }
                    Err(error) => ignore_expected_dispatch::<()>(Err(error))?,
                }
            }
        }
        Ok(())
    }

    /// 队列动作必须属于当前窗口 activation；旧窗口遗留的请求直接丢弃。
    pub(super) fn action_is_current(window: &WindowHost, request: &UiActionRequest) -> bool {
        let (runtime, activation) = window.accessibility.identity();
        request.runtime == runtime && request.activation == activation
    }

    /// 一次 `WM_CHAR`：把可打印字符插入当前聚焦的文本输入；控制字符忽略。
    ///
    /// Windows 用两条 UTF-16 代理项消息发送非 BMP 字符；宿主缓存高代理项并在
    /// 低代理项到达时组合。
    pub(super) fn char_typed(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let unit = wparam.0 as u16;
        let character = match unit {
            0xD800..=0xDBFF => {
                window.pending_high_surrogate = Some(unit);
                return Ok(());
            }
            0xDC00..=0xDFFF => {
                let Some(high) = window.pending_high_surrogate.take() else {
                    return Ok(());
                };
                char::decode_utf16([high, unit]).next().and_then(Result::ok)
            }
            _ => {
                window.pending_high_surrogate = None;
                char::from_u32(u32::from(unit))
            }
        };
        // 高代理项已经提前返回并保留令牌；其余任何 WM_CHAR 都消费令牌，
        // 未匹配时按规范清除，避免迟到字符被旧按键误伤。
        let suppression = window.char_suppression.take();
        let Some(character) = character else {
            return Ok(());
        };
        if character.is_control() {
            return Ok(());
        }
        let scan_code = scan_code(lparam);
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        if let Some(suppression) = suppression
            && suppression.scan_code == scan_code
            && suppression.at.elapsed() <= CHAR_SUPPRESSION_WINDOW
            && focused_input(&snapshot) == Some(suppression.target)
        {
            return Ok(());
        }
        let Some(focused) = focused_input(&snapshot) else {
            return Ok(());
        };
        let mut buffer = [0_u8; 4];
        let text = character.encode_utf8(&mut buffer);
        // 部分 IME 把候选确认作为 WM_CHAR 送达，而不是 GCS_RESULTSTR；
        // 组合中的字符必须走 commit，否则普通编辑会被 reducer 拒绝。
        let report = if is_composing(&snapshot, focused) {
            self.runtime.compose_commit_node(focused, text)
        } else {
            // 可打印字符是宿主 L5 默认，但插入本身在 Event turn 内完成：
            // 一次 `on:input`、一个 `TurnReport`，不形成 Input intent。
            self.runtime.type_text_node(focused, text)
        };
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        window.paint_requested = true;
        Ok(())
    }

    /// 一次 `WM_KEYDOWN`：从线程消息队列读取修饰键后进入映射本体。
    pub(super) fn key_down(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        // 任何新的 keydown 都让上一条抑制令牌失效；只有本次 turn 消费了按键
        // 才在结算后重新安装。
        window.char_suppression = None;
        let key = VIRTUAL_KEY(wparam.0 as u16);
        if key == VK_PROCESSKEY {
            // IME 已消费该键。部分 IME 在 Escape 结束组合时不发送
            // WM_IME_ENDCOMPOSITION；本地仍在组合而 OS 已无组合串时补一次取消。
            if self.local_composition_active(window)?
                && !self.os_composition_active(window)
                && self.cancel_compositions(window)?
            {
                window.paint_requested = true;
            }
            return Ok(());
        }
        // 安全：GetKeyState 只查询本线程最近一条键盘消息的修饰键状态。
        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        // AltGr 在 Windows 上表现为 Ctrl+Alt；不能把它当成编辑快捷键，
        // 否则使用 AltGr 布局的字符会被剪切/粘贴吞掉。
        let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
        if alt {
            // Alt 组合留给系统菜单与加速键预译；AltGr 的字符仍由 WM_CHAR 输入。
            return Ok(());
        }
        let repeat = lparam.0 & (1 << 30) != 0;
        let report = self.key_down_full(window, key, shift, control, repeat)?;
        if (report.outcome().consumed() || report.outcome().prevent_default())
            && let Ok(snapshot) = self.runtime.presentation_of(window.ctx)
            && let Some(focused) = focused_input(&snapshot)
        {
            // WM_CHAR 只按 scan code 匹配，不按字符；dead key/IME 组合字符
            // 由同一次 keydown 的消费状态决定是否抑制。
            window.char_suppression = Some(CharSuppression {
                target: focused,
                scan_code: scan_code(lparam),
                at: Instant::now(),
            });
        }
        Ok(())
    }

    /// 键盘映射本体：runtime keydown turn 之前的宿主层（组合/IME、编辑快捷键）
    /// 与之后仅存的滚动/绘制；控件默认动作全部由 runtime 结算。
    #[cfg(test)]
    pub(super) fn key_down_with(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
    ) -> Result<TurnReport, HostError> {
        self.key_down_full(window, key, shift, control, false)
    }

    pub(super) fn key_down_full(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
        repeat: bool,
    ) -> Result<TurnReport, HostError> {
        let modifiers = Modifiers::new(shift, control, false, false);
        let code = host_code(key);
        if key == VK_TAB {
            self.cancel_compositions(window)?;
            let report = self.dispatch_key_intent(window, Key::Tab, code, repeat, modifiers)?;
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
            return Ok(report);
        }
        if key == VK_ESCAPE
            && self
                .runtime
                .confirmation_request(window.ctx)
                .is_ok_and(|request| request.is_some())
        {
            // 组合中的 Escape 只取消组合；否则确认窗口的 Escape 等价于 Deny。
            if self.cancel_compositions(window)? {
                window.paint_requested = true;
                return Ok(TurnReport::default());
            }
            if let Err(error) = self.runtime.request_close(window.ctx) {
                // 与 WM_CLOSE 相同：契约失败已经由运行时记录为诊断，父窗口
                // 保持打开；只有目标级失败才结束消息循环。
                if !contained_request_error(&error) {
                    return Err(HostError::Close(error));
                }
            }
            // 这里同步结算了 Deny，没有经过窗口请求队列；派发结束、窗口重新
            // 入表后必须重驱动被挂起的窗口所有权交付。
            self.redrive_after_input = true;
            self.focus_after_sync = true;
            window.paint_requested = true;
            return Ok(TurnReport::default());
        }

        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        if matches!(key, VK_PRIOR | VK_NEXT) {
            let report =
                self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
            if focused_input(&snapshot).is_some_and(|node| is_composing(&snapshot, node))
                || key_default_blocked(&report)
            {
                // 组合期间翻页键归 IME；被 handler 消费的翻页键也不滚动。
                // 这两个提前返回没有显式滚动，turn 里结算的焦点需要显露。
                window.reveal_requested |= report.reveal().needs_reveal();
                return Ok(report);
            }
            // 显式滚动优先：丢弃本 turn 的显露请求与更早的 pending 显露，
            // 翻页从用户当前偏移开始；若先置位，scroll_by_key 的输入场景刷新
            // 会先应用显露，再在这个已改变的偏移上翻页。
            window.reveal_requested = false;
            self.scroll_by_key(window, key)?;
            return Ok(report);
        }
        let Some(focused) = focused_input(&snapshot) else {
            // 没有文本输入焦点时仍把 keydown 交给 runtime：焦点控件、窗口
            // fallback handler 与 Tab/Enter/Space 默认都在那里结算。
            let report =
                self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
            if matches!(key, VK_HOME | VK_END) && !key_default_blocked(&report) {
                // 显式滚动优先：丢弃本 turn 的显露请求与更早的 pending 显露。
                window.reveal_requested = false;
                self.scroll_by_key(window, key)?;
            } else {
                window.reveal_requested |= report.reveal().needs_reveal();
            }
            return Ok(report);
        };
        let composing = is_composing(&snapshot, focused);
        if key == VK_ESCAPE {
            // L0：组合中的第一个 Escape 只取消组合（连同 OS IME）；组合结束后
            // Escape 才作为用户 keydown 进入 runtime。
            if composing && self.cancel_compositions(window)? {
                window.paint_requested = true;
                return Ok(TurnReport::default());
            }
            let report = self.dispatch_key_intent(window, Key::Escape, code, repeat, modifiers)?;
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
            return Ok(report);
        }
        // 组合期间编辑键归 IME：未被 IME 消费而送到宿主的箭头、Home/End、
        // Backspace/Delete 与选择键在这里丢弃，不编辑也不触发显露。
        if composing {
            return Ok(TurnReport::default());
        }
        if let Some(action) = editor_shortcut(key, control, true, composing) {
            match action {
                EditorAction::SelectAll => {
                    let report = self.runtime.select_all_node(focused);
                    window.reveal_requested |= report
                        .as_ref()
                        .is_ok_and(|report| report.reveal().needs_reveal());
                    self.surface_turn_report(Some(window.ctx.key()), &report);
                    ignore_expected_dispatch(report)?;
                    window.paint_requested = true;
                }
                EditorAction::Undo => {
                    let report = self.runtime.undo_node(focused);
                    window.reveal_requested |= report
                        .as_ref()
                        .is_ok_and(|report| report.reveal().needs_reveal());
                    self.surface_turn_report(Some(window.ctx.key()), &report);
                    ignore_expected_dispatch(report)?;
                    window.paint_requested = true;
                }
                EditorAction::Redo => {
                    let report = self.runtime.redo_node(focused);
                    window.reveal_requested |= report
                        .as_ref()
                        .is_ok_and(|report| report.reveal().needs_reveal());
                    self.surface_turn_report(Some(window.ctx.key()), &report);
                    ignore_expected_dispatch(report)?;
                    window.paint_requested = true;
                }
                EditorAction::Copy => self.copy_selection(&snapshot, focused),
                EditorAction::Paste => self.paste_text(window, focused)?,
                EditorAction::Cut => self.cut_selection(window, &snapshot, focused)?,
            }
            return Ok(TurnReport::default());
        }
        // L3 用户 keydown → L4 控件默认全部在 runtime 内完成；宿主只保留
        // L1 快捷键、IME 与 L5 滚动/绘制。
        let report = self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
        window.reveal_requested |= report.reveal().needs_reveal();
        window.paint_requested = true;
        Ok(report)
    }

    pub(super) fn dispatch_key_intent(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        repeat: bool,
        modifiers: Modifiers,
    ) -> Result<TurnReport, HostError> {
        match self.runtime.dispatch_intent(Intent::keydown_window_with(
            window.ctx, key, code, modifiers, repeat,
        )) {
            Ok(report) => {
                self.surface_report(Some(window.ctx.key()), &report);
                Ok(report)
            }
            Err(
                DispatchError::WrongKind { .. }
                | DispatchError::Rejected { .. }
                | DispatchError::Suspended(_)
                | DispatchError::StaleNode(_)
                | DispatchError::TargetClosed,
            ) => Ok(TurnReport::default()),
            Err(error) => Err(HostError::Input(error)),
        }
    }

    /// 把聚焦输入的已提交选区写入剪贴板；不派发 `on:input`。
    pub(super) fn copy_selection(&mut self, snapshot: &PresentationSnapshot, focused: NodeId) {
        let _ = self.write_selection(snapshot, focused);
    }

    /// 写入聚焦输入的已提交选区；provider 确认成功时返回 `true`。
    ///
    /// 折叠 selection、没有 provider、provider 失败或 panic 都返回 `false`，
    /// 且不派发 `on:input`。
    pub(super) fn write_selection(
        &mut self,
        snapshot: &PresentationSnapshot,
        focused: NodeId,
    ) -> bool {
        let Some(element) = snapshot.node(focused) else {
            return false;
        };
        let Some((start, end)) = element.edit().and_then(|edit| edit.selection()) else {
            return false;
        };
        if start >= end {
            return false;
        }
        let Some(value) = element.text_value() else {
            return false;
        };
        let selected: String = value.chars().skip(start).take(end - start).collect();
        if selected.is_empty() {
            return false;
        }
        let Some(provider) = self.clipboard.as_mut() else {
            return false;
        };
        // provider 属于嵌入方；panic 与失败一样按无操作处理。
        matches!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                provider.write_text(&selected)
            })),
            Ok(Ok(()))
        )
    }

    /// 先写入选区，成功后再用 Backspace 语义删除它；写入失败不改模型。
    ///
    /// 删除只在 provider 确认后发生，因此剪贴板失败不会丢失文本。成功时
    /// 恰好一次 `on:input`，caret 落在原选区的起点。
    pub(super) fn cut_selection(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
        focused: NodeId,
    ) -> Result<(), HostError> {
        if !self.write_selection(snapshot, focused) {
            return Ok(());
        }
        let report = self.runtime.backspace_node(focused);
        window.reveal_requested |= report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.paint_requested = true;
        Ok(())
    }

    /// 读取剪贴板文本，过滤单行输入不接受的控制字符后插入聚焦输入。
    ///
    /// 空文本、非文本、读取失败或 provider panic 都不改模型；成功时只调用一次
    /// `type_text_node`，因此恰好一次 `on:input`。
    pub(super) fn paste_text(
        &mut self,
        window: &mut WindowHost,
        focused: NodeId,
    ) -> Result<(), HostError> {
        let Some(provider) = self.clipboard.as_mut() else {
            return Ok(());
        };
        let text = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| provider.read_text()))
            .ok()
            .and_then(Result::ok)
            .flatten();
        let Some(text) = text else {
            return Ok(());
        };
        let filtered = single_line_text(&text);
        if filtered.is_empty() {
            return Ok(());
        }
        let report = self.runtime.type_text_node(focused, &filtered);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        window.paint_requested = true;
        Ok(())
    }

    /// `WM_IME_STARTCOMPOSITION`：在当前聚焦输入上开始组合。
    pub(super) fn ime_start(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let Some(node) = focused_input(&snapshot) else {
            return Ok(());
        };
        if !is_composing(&snapshot, node) {
            let started = self.runtime.compose_start_node(node);
            let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
            window.reveal_requested |= reveal;
        }
        window.reveal_requested = true;
        window.paint_requested = true;
        Ok(())
    }

    /// `WM_IME_COMPOSITION`：结果串提交，组合串更新 preedit。
    pub(super) fn ime_composition(
        &mut self,
        window: &mut WindowHost,
        flags: LPARAM,
    ) -> Result<(), HostError> {
        let request = ime_request(flags.0 as u32);
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let Some(node) = focused_input(&snapshot) else {
            return Ok(());
        };
        let commit = if request.commit {
            self.composition_string(window, GCS_RESULTSTR)?
        } else {
            None
        };
        let update = if request.update {
            self.composition_string(window, GCS_COMPSTR)?
        } else {
            None
        };
        self.apply_ime_composition(window, node, request, commit, update)?;
        window.reveal_requested = true;
        window.paint_requested = true;
        Ok(())
    }

    /// 把已取出的 IME 字符串应用到运行时；与 Win32 消息解耦以便测试。
    pub(super) fn apply_ime_composition(
        &mut self,
        window: &mut WindowHost,
        node: NodeId,
        request: ImeRequest,
        commit: Option<String>,
        update: Option<String>,
    ) -> Result<(), HostError> {
        let mut composing = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?
            .node(node)
            .and_then(SnapshotElement::edit)
            .is_some_and(|edit| edit.composition().is_some());

        if request.commit {
            match commit {
                Some(text) => {
                    if !composing {
                        let started = self.runtime.compose_start_node(node);
                        let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
                        window.reveal_requested |= reveal;
                    }
                    let committed = self.runtime.compose_commit_node(node, &text);
                    let reveal = self.dispatch_report(Some(window.ctx.key()), committed)?;
                    window.reveal_requested |= reveal;
                }
                None if composing => {
                    let cancelled = self.runtime.compose_cancel_node(node);
                    let reveal = self.dispatch_report(Some(window.ctx.key()), cancelled)?;
                    window.reveal_requested |= reveal;
                }
                None => {}
            }
            composing = false;
        }
        if request.update {
            let text = update.unwrap_or_default();
            if !composing {
                let started = self.runtime.compose_start_node(node);
                let reveal = self.dispatch_report(Some(window.ctx.key()), started)?;
                window.reveal_requested |= reveal;
            }
            let updated = self.runtime.compose_update_node(node, &text);
            let reveal = self.dispatch_report(Some(window.ctx.key()), updated)?;
            window.reveal_requested |= reveal;
        }
        Ok(())
    }

    /// 取消未提交的组合；焦点丢失与 `WM_IME_ENDCOMPOSITION` 共用。
    pub(super) fn ime_cancel(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        if self.cancel_compositions(window)? {
            window.paint_requested = true;
        }
        Ok(())
    }

    /// 取消所有仍在组合的输入并通知 OS IME；返回是否取消了组合。
    ///
    /// 扫描该窗口全部输入而不是只看焦点，焦点已在宿主内移走或输入被禁用时也能清理。
    pub(super) fn cancel_compositions(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<bool, HostError> {
        let composing = self.with_presentation(window, composing_nodes)?;
        let mut cancelled = false;
        for node in composing {
            match self.runtime.compose_cancel_node(node) {
                Ok(report) => {
                    self.surface_report(Some(window.ctx.key()), &report);
                    cancelled = true;
                }
                Err(error) => ignore_expected_dispatch::<()>(Err(error))?,
            }
        }
        if cancelled {
            self.notify_ime_cancel(window);
            window.reveal_requested = true;
        }
        Ok(cancelled)
    }

    /// 运行时已无聚焦组合、OS IME 组合串仍在时丢弃 OS 组合串。
    ///
    /// 外部 reset（共享 Signal、worker 交付、文件对话框结果等）只在运行时取消
    /// preedit；OS IME 不知道这次取消，会继续接收按键，下一次 `COMPSTR` 把
    /// preedit 重新带回编辑器，候选确认时提交已取消的内容。正常组合路径里
    /// 两者同进同退，不会触碰 IME。
    pub(super) fn reconcile_ime_composition(
        &mut self,
        window: &mut WindowHost,
        runtime_composing: bool,
    ) {
        if !runtime_composing && self.os_composition_active(window) {
            self.notify_ime_cancel(window);
        }
    }

    pub(super) fn notify_ime_cancel(&mut self, window: &mut WindowHost) {
        #[cfg(test)]
        {
            window.ime_cancel_notifications += 1;
        }
        // 安全：HIMC 由 ImmGetContext 获取并与 HWND 配对释放。
        unsafe {
            let himc = ImmGetContext(window.hwnd());
            if !himc.0.is_null() {
                let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                let _ = ImmReleaseContext(window.hwnd(), himc);
            }
        }
    }

    /// 运行时里是否有聚焦输入仍在组合。
    pub(super) fn local_composition_active(&self, window: &WindowHost) -> Result<bool, HostError> {
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        Ok(focused_composition(&snapshot))
    }

    /// OS IME 当前是否仍有组合串；Escape 取消后部分 IME 直接清空它。
    pub(super) fn os_composition_active(&self, window: &WindowHost) -> bool {
        #[cfg(test)]
        if let Some(active) = window.os_composition {
            return active;
        }
        // 安全：himc 与 HWND 配对；只查询组合串长度，不读取缓冲。
        let himc = unsafe { ImmGetContext(window.hwnd()) };
        if himc.0.is_null() {
            return false;
        }
        let bytes = unsafe { ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0) };
        unsafe {
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
        bytes > 0
    }

    pub(super) fn composition_string(
        &self,
        window: &WindowHost,
        kind: IME_COMPOSITION_STRING,
    ) -> Result<Option<String>, HostError> {
        // 安全：himc 由 ImmGetContext 返回，读取的缓冲在调用期间有效。
        let himc = unsafe { ImmGetContext(window.hwnd()) };
        if himc.0.is_null() {
            return Ok(None);
        }
        let result: Result<Option<String>, HostError> = (|| {
            let bytes = unsafe { ImmGetCompositionStringW(himc, kind, None, 0) };
            if bytes <= 0 {
                return Ok(None);
            }
            let mut buffer = vec![0_u16; bytes as usize / 2];
            let written = unsafe {
                ImmGetCompositionStringW(himc, kind, Some(buffer.as_mut_ptr().cast()), bytes as u32)
            };
            if written <= 0 {
                return Ok(None);
            }
            buffer.truncate(written as usize / 2);
            String::from_utf16(&buffer).map(Some).map_err(|_| {
                HostError::Window(String::from("IME composition was not valid UTF-16"))
            })
        })();
        // 安全：himc 与获取它的 HWND 配对释放。
        unsafe {
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
        result
    }

    /// 把组合位置告诉 IME，并用 preedit 起点定位候选窗口。
    ///
    /// 系统组合窗口本身被 `WM_IME_STARTCOMPOSITION` 的窗口过程分支抑制；这里的
    /// `COMPOSITIONFORM` 仍参与候选窗定位。两个结构的坐标相对窗口左上角，不是屏幕坐标。
    /// 组合起点 caret 离开视口时把两个窗口移出工作区，隐藏候选窗。
    pub(super) fn position_ime(&self, window: &WindowHost, snapshot: &PresentationSnapshot) {
        let Some(node) = focused_input(snapshot) else {
            return;
        };
        if !is_composing(snapshot, node) {
            return;
        }
        let Some(scene) = &window.scene else {
            return;
        };
        // 候选窗锚在 preedit 起点，而不是 caret（preedit 末尾）。
        let composition_start = snapshot
            .node(node)
            .and_then(SnapshotElement::edit)
            .and_then(|edit| edit.composition())
            .map(|(start, _)| start);
        let caret = composition_start
            .and_then(|start| {
                scene
                    .node(node)
                    .and_then(|element| element.caret_at_value(start))
            })
            .or_else(|| scene.caret(node));
        let point = caret
            .and_then(|caret| ime_candidate_point(scene.viewport(), caret))
            .unwrap_or(HIDDEN_IME_POINT);
        // 安全：HIMC 由 ImmGetContext 获取；两个结构都是本地值。
        unsafe {
            let himc = ImmGetContext(window.hwnd());
            if himc.0.is_null() {
                return;
            }
            let composition = COMPOSITIONFORM {
                dwStyle: CFS_POINT,
                ptCurrentPos: point,
                rcArea: RECT::default(),
            };
            let candidate = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_CANDIDATEPOS,
                ptCurrentPos: point,
                rcArea: RECT::default(),
            };
            let _ = ImmSetCompositionWindow(himc, &composition);
            let _ = ImmSetCandidateWindow(himc, &candidate);
            let _ = ImmReleaseContext(window.hwnd(), himc);
        }
    }

    /// 用已构建的场景重新命中最后的指针位置；只刷新 hover。
    ///
    /// 场景构建前与输入派发前调用。按压目标是 capture-based 的，不在这里
    /// 重新评估；目标失效由构建后的 [`Host::revalidate_pointer`] 清除。
    pub(super) fn rehit_hover(&self, window: &mut WindowHost) -> bool {
        let Some(point) = window.pointer else {
            return false;
        };
        let Some(scene) = window.scene.as_ref() else {
            return false;
        };
        let hit = (!scene.scrollbar().is_some_and(|bar| bar.hit(point)))
            .then(|| scene.hit_test(point))
            .flatten();
        let enabled = hit.filter(|node| {
            scene.node(*node).is_some_and(|element| !element.disabled())
                && !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
        });
        if enabled == window.hovered {
            return false;
        }
        window.hovered = enabled;
        true
    }

    /// 用新场景重新命中最后的指针位置；返回是否需要按新瞬态重建。
    ///
    /// `clear_press` 为 false 时保留 capture-based 的按压目标，用于滚动触发
    /// 的重建：滚动不按新的 hover 重新评估按压，松开时仍按命中结果决定激活。
    /// 但目标在最新场景中已经不存在、被禁用或已卸载时，按压必须立即清除，
    /// 与是否由滚动触发无关。
    pub(super) fn revalidate_pointer(
        &mut self,
        window: &mut WindowHost,
        scene: &Scene,
        clear_press: bool,
    ) -> bool {
        let Some(point) = window.pointer else {
            return false;
        };
        // 覆盖层滚动条优先：指针在它上面时没有元素 hover，按压也不保留。
        let hit = (!scene.scrollbar().is_some_and(|bar| bar.hit(point)))
            .then(|| scene.hit_test(point))
            .flatten();
        let enabled = hit.filter(|node| {
            scene.node(*node).is_some_and(|e| !e.disabled())
                && !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
        });
        let hover_changed = enabled != window.hovered;
        let press_stale = window.pressed.is_some_and(|pressed| {
            scene.node(pressed).is_none_or(|element| element.disabled())
                || self
                    .runtime
                    .node_effectively_disabled(pressed)
                    .unwrap_or(true)
        });
        let dblclick_stale = window.pressed_dblclick.is_some_and(|pressed| {
            scene.node(pressed).is_none_or(|element| element.disabled())
                || self
                    .runtime
                    .node_effectively_disabled(pressed)
                    .unwrap_or(true)
        });
        let press_cleared = press_stale
            || (clear_press
                && window.pressed.is_some_and(|pressed| {
                    hit.and_then(|hit| self.runtime.click_target(hit).ok().flatten())
                        != Some(pressed)
                }));
        let dblclick_cleared = dblclick_stale
            || (clear_press
                && window.pressed_dblclick.is_some_and(|pressed| {
                    hit.and_then(|hit| self.runtime.dblclick_target(hit).ok().flatten())
                        != Some(pressed)
                }));
        if !hover_changed && !press_cleared && !dblclick_cleared {
            return false;
        }
        window.hovered = enabled;
        if press_cleared {
            window.pressed = None;
        }
        if dblclick_cleared {
            window.pressed_dblclick = None;
        }
        true
    }

    /// 只给可见且注册了 `on_drop` 的窗口安装 OLE drop target。
    ///
    /// 隐藏宿主从不初始化 OLE，也不注册 target；窗口隐藏、关闭或失去处理器时
    /// 撤销注册。重新显示或重开会创建新的 target 与空队列。启用状态由 COM
    /// 回调在每次拖动时检查，窗口重新启用不必重建 target。
    pub(super) fn sync_drop_targets(&mut self) -> Result<(), HostError> {
        if !self.show_windows {
            for window in self.windows.values_mut() {
                window.drop_target = None;
            }
            return Ok(());
        }
        let states: Vec<(&'static str, bool, HWND)> = self
            .windows
            .iter()
            .map(|(key, window)| {
                (
                    *key,
                    should_register(
                        self.show_windows,
                        self.runtime.window_visible(window.ctx),
                        self.runtime.window_has_drop_handler(window.ctx),
                    ),
                    window.hwnd(),
                )
            })
            .collect();
        for (key, should, hwnd) in states {
            if !should {
                if let Some(window) = self.windows.get_mut(key) {
                    window.drop_target = None;
                }
                continue;
            }
            if self
                .windows
                .get(key)
                .is_some_and(|window| window.drop_target.is_some())
            {
                continue;
            }
            self.ensure_ole()
                .map_err(|error| HostError::DragDrop(DragDropError::from_ole(error)))?;
            let target = DropRegistration::register(hwnd).map_err(HostError::DragDrop)?;
            if let Some(window) = self.windows.get_mut(key) {
                window.drop_target = Some(target);
            }
        }
        Ok(())
    }

    /// 派发一条 `DROP`：执行本窗口排队的交付，再结算处理器产生的请求与重绘。
    pub(super) fn drain_drop_message(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| host.drain_drop(window));
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
        if let Err(error) = self.settle_requests() {
            self.deferred_error.get_or_insert(error);
        }
        if let Err(error) = self.repaint_changed_windows() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 取走 OLE target 排队的路径并交给运行时；一次 drop 只运行一次处理器。
    pub(super) fn drain_drop(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let paths = window
            .drop_target
            .as_ref()
            .and_then(DropRegistration::take_pending);
        let Some(paths) = paths else {
            return Ok(());
        };
        // OLE 接受与这条消息的派发之间，窗口可能被隐藏、挂起或关闭；
        // 运行时拒绝这些已经无效的投递是正常的竞态结果，不是宿主失败。
        match self.runtime.drop_files(window.ctx, paths) {
            Ok(report) => {
                self.surface_report(Some(window.ctx.key()), &report);
                window.reveal_requested |= report.reveal().needs_reveal();
            }
            Err(
                DropError::Stale
                | DropError::Hidden
                | DropError::Suspended
                | DropError::Empty
                | DropError::NoHandler,
            ) => {}
            Err(error) => return Err(HostError::Drop(error)),
        }
        window.paint_requested = true;
        Ok(())
    }
}

/// 唤醒窗口的 UI 线程，drain OLE drop target 排队的路径。
pub(crate) fn post_drop_drain(hwnd: HWND) -> bool {
    // 安全：HWND 由窗口条目持有；消息只排队，不跨线程解引用。
    unsafe { PostMessageW(Some(hwnd), host_message::DROP, WPARAM(0), LPARAM(0)).is_ok() }
}

/// 指针下的悬停目标；覆盖层滚动条优先，落在它上面时没有元素 hover。
pub(super) fn hover_at(scene: &Scene, point: Point) -> Option<NodeId> {
    if scene.scrollbar().is_some_and(|bar| bar.hit(point)) {
        return None;
    }
    let node = scene.hit_test(point)?;
    (!scene.node(node)?.disabled()).then_some(node)
}

/// 快照中从根到目标节点的路径；目标不在快照中时返回空。
pub(super) fn node_path(snapshot: &PresentationSnapshot, target: Option<NodeId>) -> Vec<NodeId> {
    fn find(nodes: &[SnapshotNode], target: NodeId, path: &mut Vec<NodeId>) -> bool {
        for node in nodes {
            if let SnapshotNode::Element(element) = node {
                path.push(element.id());
                if element.id() == target || find(element.children(), target, path) {
                    return true;
                }
                path.pop();
            }
        }
        false
    }

    let Some(target) = target else {
        return Vec::new();
    };
    let mut path = Vec::new();
    if find(snapshot.roots(), target, &mut path) {
        path.reverse();
        path
    } else {
        Vec::new()
    }
}

/// 用当前快照与宿主瞬态刷新交互路径；路径内容变化时推进 generation。
pub(super) fn refresh_interaction_paths(snapshot: &PresentationSnapshot, window: &mut WindowHost) {
    let hover = node_path(snapshot, window.hovered);
    let press = node_path(snapshot, window.pressed);
    let focus = node_path(snapshot, snapshot.focus());
    if window.interaction.hover_path() == hover.as_slice()
        && window.interaction.press_path() == press.as_slice()
        && window.interaction.focus_path() == focus.as_slice()
    {
        return;
    }
    let generation = window.interaction.generation().wrapping_add(1);
    window.interaction = InteractionPaths::new(hover, press, focus, generation);
}

/// 命中元素可以没有对应 handler（例如静态按钮）、处于不可聚焦、挂起或已卸载
/// 状态，或在派发过程中被 handler 重挂载而失效；这些拒绝是正常交互结果，
/// 不是宿主失败。指针、键盘与 UIA 动作共用这一个判定。
pub(super) fn ignore_expected_dispatch<T>(
    result: Result<T, DispatchError>,
) -> Result<(), HostError> {
    match result {
        Ok(_)
        | Err(
            DispatchError::WrongKind { .. }
            | DispatchError::Rejected { .. }
            | DispatchError::Suspended(_)
            | DispatchError::StaleNode(_),
        ) => Ok(()),
        Err(error) => Err(HostError::Input(error)),
    }
}

/// 指针激活时的修饰键快照；与 keydown 使用同一份 `GetKeyState` 语义。
pub(super) fn pointer_modifiers() -> Modifiers {
    // 安全：GetKeyState 只查询本线程最近一条消息的修饰键状态。
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
    let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
    Modifiers::new(shift, control, alt, false)
}

pub(super) fn pointer_point(lparam: LPARAM, scale: f32) -> Point {
    let x = (lparam.0 & 0xffff) as u16 as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as f32;
    Point::new(x / scale, y / scale)
}

/// 一次被消费的 keydown；下一条同 target/scan code 的 WM_CHAR 必须丢弃。
#[derive(Clone, Copy)]
pub(super) struct CharSuppression {
    target: NodeId,
    scan_code: u32,
    at: Instant,
}

pub(super) const CHAR_SUPPRESSION_WINDOW: Duration = Duration::from_millis(50);

/// 扫描码来自键盘消息的 LPARAM 16..23 位；测试消息通常为 0。
pub(super) const fn scan_code(lparam: LPARAM) -> u32 {
    ((lparam.0 >> 16) & 0xff) as u32
}

/// 一条 `WM_IME_COMPOSITION` 同时可能带结果串与新组合串。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ImeRequest {
    pub(super) commit: bool,
    pub(super) update: bool,
}

pub(super) fn ime_request(flags: u32) -> ImeRequest {
    ImeRequest {
        commit: flags & GCS_RESULTSTR.0 != 0,
        update: flags & GCS_COMPSTR.0 != 0,
    }
}

pub(super) fn focused_input(snapshot: &PresentationSnapshot) -> Option<NodeId> {
    snapshot
        .focus()
        .and_then(|node| snapshot.node(node))
        .filter(|element| element.tag() == "text-input" && !element.disabled())
        .map(SnapshotElement::id)
}

pub(super) fn is_composing(snapshot: &PresentationSnapshot, node: NodeId) -> bool {
    snapshot
        .node(node)
        .and_then(SnapshotElement::edit)
        .is_some_and(|edit| edit.composition().is_some())
}

/// 聚焦输入是否仍在组合；没有聚焦输入时视为未组合。
pub(super) fn focused_composition(snapshot: &PresentationSnapshot) -> bool {
    focused_input(snapshot).is_some_and(|node| is_composing(snapshot, node))
}

/// 任意文本输入是否仍在组合；焦点移动不会结束组合。
pub(super) fn any_composition(snapshot: &PresentationSnapshot) -> bool {
    snapshot.elements().any(|element| {
        element.tag() == "text-input"
            && element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
    })
}

/// 快照里所有仍在组合的文本输入。
pub(super) fn composing_nodes(snapshot: &PresentationSnapshot) -> Vec<NodeId> {
    snapshot
        .elements()
        .filter(|element| element.tag() == "text-input")
        .filter(|element| {
            element
                .edit()
                .is_some_and(|edit| edit.composition().is_some())
        })
        .map(SnapshotElement::id)
        .collect()
}

/// 隐藏候选窗的锚点：远离所有显示器工作区。
pub(super) const HIDDEN_IME_POINT: POINT = POINT {
    x: -32_000,
    y: -32_000,
};

/// 组合窗与候选窗的客户区物理锚点；`None` 表示组合起点 caret 已完全离开视口。
///
/// 锚点取 caret 左上角并 clamp 进客户区：部分越界的 caret 仍把候选窗留在窗口内，
/// 完全离开视口时调用方隐藏候选窗，而不是沿用上一次场景的锚点（ADR-0010）。
pub(super) fn ime_candidate_point(viewport: Viewport, caret: Rect) -> Option<POINT> {
    if caret.right() <= 0.0
        || caret.bottom() <= 0.0
        || caret.x >= viewport.width()
        || caret.y >= viewport.height()
    {
        return None;
    }
    let scale = viewport.scale();
    Some(POINT {
        x: (caret.x * scale)
            .round()
            .clamp(0.0, viewport.width() * scale) as i32,
        y: (caret.y * scale)
            .round()
            .clamp(0.0, viewport.height() * scale) as i32,
    })
}

/// 宿主虚拟键到 runtime `Key` 的映射；未建模的键交给用户 handler 作为
/// `Key::Other`，宿主自身不再为它们提供默认动作。
pub(super) const fn host_key(key: VIRTUAL_KEY) -> Key {
    match key.0 {
        k if k == VK_ESCAPE.0 => Key::Escape,
        k if k == VK_RETURN.0 => Key::Enter,
        k if k == VK_TAB.0 => Key::Tab,
        k if k == VK_SPACE.0 => Key::Space,
        k if k == VK_BACK.0 => Key::Backspace,
        k if k == VK_DELETE.0 => Key::Delete,
        k if k == VK_LEFT.0 => Key::ArrowLeft,
        k if k == VK_RIGHT.0 => Key::ArrowRight,
        k if k == VK_UP.0 => Key::ArrowUp,
        k if k == VK_DOWN.0 => Key::ArrowDown,
        k if k == VK_HOME.0 => Key::Home,
        k if k == VK_END.0 => Key::End,
        k if k == VK_PRIOR.0 => Key::PageUp,
        k if k == VK_NEXT.0 => Key::PageDown,
        0x2D => Key::Insert,
        0x30..=0x39 => Key::Character((b'0' + (key.0 - 0x30) as u8) as char),
        0x41..=0x5A => Key::Character((key.0 as u8 as char).to_ascii_lowercase()),
        0x70..=0x87 => Key::Function((key.0 - 0x6F) as u8),
        _ => Key::Other,
    }
}

/// 宿主虚拟键到物理 `Code` 的映射；其它键保留虚拟键值。
pub(super) const fn host_code(key: VIRTUAL_KEY) -> Code {
    match key.0 {
        k if k == VK_ESCAPE.0 => Code::Escape,
        k if k == VK_RETURN.0 => Code::Enter,
        k if k == VK_TAB.0 => Code::Tab,
        k if k == VK_SPACE.0 => Code::Space,
        k if k == VK_BACK.0 => Code::Backspace,
        k if k == VK_DELETE.0 => Code::Delete,
        k if k == VK_LEFT.0 => Code::ArrowLeft,
        k if k == VK_RIGHT.0 => Code::ArrowRight,
        k if k == VK_UP.0 => Code::ArrowUp,
        k if k == VK_DOWN.0 => Code::ArrowDown,
        k if k == VK_HOME.0 => Code::Home,
        k if k == VK_END.0 => Code::End,
        k if k == VK_PRIOR.0 => Code::PageUp,
        k if k == VK_NEXT.0 => Code::PageDown,
        0x2D => Code::Insert,
        0x30..=0x39 => Code::Digit((key.0 - 0x30) as u8),
        0x41..=0x5A => Code::Key((key.0 as u8 as char).to_ascii_lowercase()),
        0x70..=0x87 => Code::Function((key.0 - 0x6F) as u8),
        other => Code::Other(other as u32),
    }
}

/// runtime 结算后，宿主是否仍应执行自己的原生默认动作（滚动等）。
pub(super) fn key_default_blocked(report: &TurnReport) -> bool {
    !report.is_ok() || report.outcome().consumed() || report.outcome().prevent_default()
}
