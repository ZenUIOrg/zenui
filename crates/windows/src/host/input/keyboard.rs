//! 键盘消息、快捷键、字符抑制与按键映射翻译。

use super::*;

use crate::host::ime::{any_composition, focused_input, is_composing};

use zenui_presentation::SnapshotElement;
use zenui_render::{CaretMotion, UserSelectVal};

impl Host {
    /// 一次 `WM_CHAR`：把可打印字符插入当前聚焦的文本输入；控制字符忽略。
    ///
    /// Windows 用两条 UTF-16 代理项消息发送非 BMP 字符；宿主缓存高代理项并在
    /// 低代理项到达时组合。
    pub(in crate::host) fn char_typed(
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
    pub(in crate::host) fn key_down(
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
        let meta = current_meta_modifier();
        let repeat = lparam.0 & (1 << 30) != 0;
        let report = self.key_down_full_with_meta(window, key, shift, control, meta, repeat)?;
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

    /// 一次 `WM_KEYUP`：将键抬起路由到 runtime（`on:keyup` 捕获/目标/冒泡）。
    pub(in crate::host) fn key_up(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<(), HostError> {
        let key = VIRTUAL_KEY(wparam.0 as u16);
        if key == VK_PROCESSKEY {
            return Ok(());
        }
        let modifiers = pointer_modifiers();
        let report =
            self.dispatch_keyup_intent(window, host_key(key), host_code(key), modifiers)?;
        window.reveal_requested |= report.reveal().needs_reveal();
        window.paint_requested = true;
        Ok(())
    }

    /// 一次 `WM_SYSKEYDOWN`：Alt 瞬态、Alt+方向键（Combobox/Select）、Alt 助记符与原生菜单边界。
    ///
    /// 有原生菜单的窗口把 Alt+字母 留给系统菜单，但仍路由 `Alt+Arrow*` 供焦点控件处理；
    /// 没有菜单时 Alt+字母 同样作为窗口内助记符进入 runtime。Ctrl+Alt（AltGr）与 IME 组合期间不路由。
    pub(in crate::host) fn system_key_down(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let key = VIRTUAL_KEY(wparam.0 as u16);
        // 安全：GetKeyState 只查询本线程最近一条键盘消息的修饰键状态。
        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        let repeat = lparam.0 & (1 << 30) != 0;
        let report = self.system_key_down_full(window, key, shift, control, repeat)?;
        if let Some(report) = report {
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
        }
        Ok(())
    }

    /// `WM_SYSKEYUP`：松开 Alt 时结束助记符显示，并路由 `KeyUp` 给 runtime。
    pub(in crate::host) fn system_key_up(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Result<(), HostError> {
        let key = VIRTUAL_KEY(wparam.0 as u16);
        if key == VK_MENU {
            self.set_access_keys_visible(window, false);
            return Ok(());
        }
        if key == VK_PROCESSKEY {
            return Ok(());
        }
        let modifiers = pointer_modifiers();
        let report =
            self.dispatch_keyup_intent(window, host_key(key), host_code(key), modifiers)?;
        window.reveal_requested |= report.reveal().needs_reveal();
        window.paint_requested = true;
        Ok(())
    }

    /// 系统键映射本体；测试用它注入修饰键与 repeat 状态。
    pub(in crate::host) fn system_key_down_full(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
        repeat: bool,
    ) -> Result<Option<TurnReport>, HostError> {
        if key == VK_MENU {
            self.set_access_keys_visible(window, true);
            return Ok(None);
        }
        if key == VK_PROCESSKEY {
            return Ok(None);
        }
        // AltGr 在 Windows 上表现为 Ctrl+Alt；它的字符由 WM_CHAR 输入。
        if control {
            return Ok(None);
        }
        let mapped = host_key(key);
        let is_alt_arrow = matches!(
            mapped,
            Key::ArrowDown | Key::ArrowUp | Key::ArrowLeft | Key::ArrowRight
        );
        // 有原生菜单的窗口把 Alt+字母 留给系统菜单；`Alt+Arrow*` 始终交给焦点控件（Combobox/Select/DatePicker）。
        if !is_alt_arrow && (window.menu.is_some() || !matches!(mapped, Key::Character(_))) {
            return Ok(None);
        }
        // 组合期间按键归 IME；助记符与 Alt 导航在组合结束后恢复。
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        if any_composition(&snapshot) {
            return Ok(None);
        }
        let modifiers = Modifiers::new(shift, false, true, current_meta_modifier());
        let report = self.dispatch_key_intent(window, mapped, host_code(key), repeat, modifiers)?;
        Ok(Some(report))
    }

    /// 设置 Alt 助记符显示瞬态；变化时推进环境代际并请求重绘。
    fn set_access_keys_visible(&mut self, window: &mut WindowHost, visible: bool) {
        if window.access_keys_visible == visible {
            return;
        }
        // 原生菜单窗口的 Alt 归系统菜单；帧内助记符不显示。
        if visible && window.menu.is_some() {
            return;
        }
        window.access_keys_visible = visible;
        window.paint_requested = true;
        bump_env_generation(window);
    }

    /// 键盘映射本体：runtime keydown turn 之前的宿主层（组合/IME、编辑快捷键）
    /// 与之后仅存的滚动/绘制；控件默认动作全部由 runtime 结算。
    #[cfg(test)]
    pub(in crate::host) fn key_down_with(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
    ) -> Result<TurnReport, HostError> {
        self.key_down_full(window, key, shift, control, false)
    }

    #[cfg(test)]
    pub(in crate::host) fn key_down_full(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
        repeat: bool,
    ) -> Result<TurnReport, HostError> {
        self.key_down_full_with_meta(window, key, shift, control, false, repeat)
    }

    pub(in crate::host) fn key_down_full_with_meta(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
        meta: bool,
        repeat: bool,
    ) -> Result<TurnReport, HostError> {
        let modifiers = Modifiers::new(shift, control, false, meta);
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
        // 多行编辑器的视觉行导航：宿主按场景 caret 几何算好目标偏移，随
        // keydown 提示交给 runtime 的 L4 默认。翻页键不再滚动外部容器，
        // 目标由输入自己的内部滚动显露之后跟随。
        if !control
            && let Some(node) = focused_input(&snapshot)
            && snapshot.node(node).is_some_and(SnapshotElement::multiline)
            && !is_composing(&snapshot, node)
            && let Some(motion) = multiline_motion(key)
        {
            let target = self.multiline_caret_target(window, node, motion);
            let effective = nav_modifiers(window, node, key, modifiers);
            let report = self.dispatch_key_intent_with_caret(
                window,
                host_key(key),
                code,
                repeat,
                effective,
                target,
            )?;
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
            return Ok(report);
        }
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
            // fallback handler 与 Tab/Enter/Space/Escape 默认都在那里结算。
            let kb_before = self.runtime.keyboard_pressed_node(Some(window.ctx));
            let report =
                self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
            if self.runtime.keyboard_pressed_node(Some(window.ctx)) != kb_before {
                window.paint_requested = true;
            }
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
        // Ctrl+Left/Right 的词移动与 Ctrl+Backspace/Delete 的词删除使用
        // 已提交场景的分词语料（应用词典）；提示随 keydown 交给 runtime。
        if control && let Some(hint) = self.word_key_hint(window, focused, key)? {
            let effective = nav_modifiers(window, focused, key, modifiers);
            let report = self.dispatch_key_intent_with_hint(
                window,
                host_key(key),
                code,
                repeat,
                effective,
                hint,
            )?;
            window.reveal_requested |= report.reveal().needs_reveal();
            window.paint_requested = true;
            return Ok(report);
        }
        if let Some(action) = editor_shortcut(key, control, shift, true, composing) {
            // 先跑组件与用户的 `on:keydown`（L3），若未被 `consume()`/`prevent_default()` 拦截
            // 再执行内置编辑快捷键默认动作（L4/L5），与 W3C UI Events 与桌面组件约定一致。
            let key_report =
                self.dispatch_key_intent(window, host_key(key), code, repeat, modifiers)?;
            if key_default_blocked(&key_report) {
                window.reveal_requested |= key_report.reveal().needs_reveal();
                window.paint_requested = true;
                return Ok(key_report);
            }
            match action {
                EditorAction::SelectAll => {
                    let blocked = window
                        .scene
                        .as_ref()
                        .and_then(|scene| scene.node(focused))
                        .is_some_and(|element| element.user_select() == UserSelectVal::None);
                    if !blocked {
                        let report = self.runtime.select_all_node(focused);
                        window.reveal_requested |= report
                            .as_ref()
                            .is_ok_and(|report| report.reveal().needs_reveal());
                        self.surface_turn_report(Some(window.ctx.key()), &report);
                        ignore_expected_dispatch(report)?;
                        window.paint_requested = true;
                    }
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
                EditorAction::Copy => {
                    let (reveal, paint) =
                        self.copy_selection_node(window.ctx.key(), &snapshot, focused)?;
                    window.reveal_requested |= reveal;
                    window.paint_requested |= paint;
                }
                EditorAction::Paste => {
                    let (reveal, paint) =
                        self.paste_text_node(window.ctx.key(), &snapshot, focused)?;
                    window.reveal_requested |= reveal;
                    window.paint_requested |= paint;
                }
                EditorAction::Cut => {
                    let (reveal, paint) =
                        self.cut_selection_node(window.ctx.key(), &snapshot, focused)?;
                    window.reveal_requested |= reveal;
                    window.paint_requested |= paint;
                }
            }
            return Ok(key_report);
        }
        // L3 用户 keydown → L4 控件默认全部在 runtime 内完成；宿主只保留
        // L1 快捷键、IME 与 L5 滚动/绘制。
        let effective = nav_modifiers(window, focused, key, modifiers);
        let report = self.dispatch_key_intent(window, host_key(key), code, repeat, effective)?;
        window.reveal_requested |= report.reveal().needs_reveal();
        window.paint_requested = true;
        Ok(report)
    }

    pub(in crate::host) fn dispatch_key_intent(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        repeat: bool,
        modifiers: Modifiers,
    ) -> Result<TurnReport, HostError> {
        self.dispatch_key_intent_with_caret(window, key, code, repeat, modifiers, None)
    }

    pub(in crate::host) fn dispatch_keyup_intent(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        modifiers: Modifiers,
    ) -> Result<TurnReport, HostError> {
        match self
            .runtime
            .dispatch_intent(Intent::keyup_window_with(window.ctx, key, code, modifiers))
        {
            Ok(report) => {
                self.surface_report(Some(window.ctx.key()), &report);
                Ok(report)
            }
            Err(
                DispatchError::WrongKind { .. }
                | DispatchError::Rejected { .. }
                | DispatchError::Suspended(_)
                | DispatchError::StaleNode(_)
                | DispatchError::Inert(_)
                | DispatchError::TargetClosed,
            ) => Ok(TurnReport::default()),
            Err(error) => Err(HostError::Input(error)),
        }
    }

    /// 带视觉行导航目标的 keydown；`caret` 只由多行输入的默认动作读取。
    fn dispatch_key_intent_with_caret(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        repeat: bool,
        modifiers: Modifiers,
        caret: Option<usize>,
    ) -> Result<TurnReport, HostError> {
        self.dispatch_key_intent_with_hint(
            window,
            key,
            code,
            repeat,
            modifiers,
            TextKeyHint::new(caret, None),
        )
    }

    /// 带词移动/删除提示的 keydown；错误与目标级拒绝的映射同直接 keydown。
    fn dispatch_key_intent_with_hint(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        repeat: bool,
        modifiers: Modifiers,
        hint: TextKeyHint,
    ) -> Result<TurnReport, HostError> {
        match self
            .runtime
            .dispatch_intent(Intent::keydown_window_with_hint(
                window.ctx, key, code, modifiers, repeat, hint,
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
                | DispatchError::Inert(_)
                | DispatchError::TargetClosed,
            ) => Ok(TurnReport::default()),
            Err(error) => Err(HostError::Input(error)),
        }
    }

    /// Ctrl+Left/Right 与 Ctrl+Backspace/Delete 的已提交场景提示。
    ///
    /// 词边界来自整形使用的分词语料；场景尚未就绪、焦点输入没有编辑
    /// 状态或已在文档端点时返回 `None`，按键退回 runtime 的字素默认。
    fn word_key_hint(
        &mut self,
        window: &mut WindowHost,
        node: NodeId,
        key: VIRTUAL_KEY,
    ) -> Result<Option<TextKeyHint>, HostError> {
        let backward = key == VK_LEFT || key == VK_BACK;
        let forward = key == VK_RIGHT || key == VK_DELETE;
        if !backward && !forward {
            return Ok(None);
        }
        self.refresh_input_scene(window)?;
        let Some(scene) = window.scene.as_ref() else {
            return Ok(None);
        };
        let Some(caret) = self
            .runtime
            .presentation_of(window.ctx)
            .ok()
            .and_then(|snapshot| {
                snapshot
                    .node(node)
                    .and_then(|element| element.edit())
                    .map(|edit| edit.caret())
            })
        else {
            return Ok(None);
        };
        let delete = key == VK_BACK || key == VK_DELETE;
        let hint = if delete {
            if backward {
                scene
                    .word_before(node, caret)
                    .map(|start| TextKeyHint::new(None, Some((start, caret))))
            } else {
                scene
                    .word_after(node, caret)
                    .map(|end| TextKeyHint::new(None, Some((caret, end))))
            }
        } else if backward {
            scene
                .word_before(node, caret)
                .map(|target| TextKeyHint::new(Some(target), None))
        } else {
            scene
                .word_after(node, caret)
                .map(|target| TextKeyHint::new(Some(target), None))
        };
        Ok(hint)
    }

    /// 多行输入的视觉行目标：先把场景推进到最新已提交帧，再按已提交 caret
    /// 计算。目标偏移随后作为 keydown 提示进入同一 turn 的默认动作。
    fn multiline_caret_target(
        &mut self,
        window: &mut WindowHost,
        node: NodeId,
        motion: CaretMotion,
    ) -> Option<usize> {
        self.refresh_input_scene(window).ok()?;
        let caret = self
            .runtime
            .presentation_of(window.ctx)
            .ok()?
            .node(node)?
            .edit()?
            .caret();
        window.scene.as_ref()?.caret_motion(node, caret, motion)
    }
}

/// 一次被消费的 keydown；下一条同 target/scan code 的 WM_CHAR 必须丢弃。
#[derive(Clone, Copy)]
pub(in crate::host) struct CharSuppression {
    target: NodeId,
    scan_code: u32,
    at: Instant,
}

pub(in crate::host) const CHAR_SUPPRESSION_WINDOW: Duration = Duration::from_millis(50);

/// 扫描码来自键盘消息的 LPARAM 16..23 位；测试消息通常为 0。
pub(in crate::host) const fn scan_code(lparam: LPARAM) -> u32 {
    ((lparam.0 >> 16) & 0xff) as u32
}

/// 宿主虚拟键到 runtime `Key` 的映射；未建模的键交给用户 handler 作为
/// `Key::Other`，宿主自身不再为它们提供默认动作。
pub(in crate::host) const fn host_key(key: VIRTUAL_KEY) -> Key {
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
        k if k >= VK_NUMPAD0.0 && k <= VK_NUMPAD9.0 => {
            Key::Character((b'0' + (k - VK_NUMPAD0.0) as u8) as char)
        }
        k if k == VK_MULTIPLY.0 => Key::Character('*'),
        k if k == VK_ADD.0 => Key::Character('+'),
        k if k == VK_SUBTRACT.0 => Key::Character('-'),
        k if k == VK_DECIMAL.0 => Key::Character('.'),
        k if k == VK_DIVIDE.0 => Key::Character('/'),
        k if k == VK_OEM_1.0 => Key::Character(';'),
        k if k == VK_OEM_PLUS.0 => Key::Character('='),
        k if k == VK_OEM_COMMA.0 => Key::Character(','),
        k if k == VK_OEM_MINUS.0 => Key::Character('-'),
        k if k == VK_OEM_PERIOD.0 => Key::Character('.'),
        k if k == VK_OEM_2.0 => Key::Character('/'),
        k if k == VK_OEM_3.0 => Key::Character('`'),
        k if k == VK_OEM_4.0 => Key::Character('['),
        k if k == VK_OEM_5.0 => Key::Character('\\'),
        k if k == VK_OEM_6.0 => Key::Character(']'),
        k if k == VK_OEM_7.0 => Key::Character('\''),
        0x70..=0x87 => Key::Function((key.0 - 0x6F) as u8),
        _ => Key::Other,
    }
}

const fn is_nav_vkey(key: VIRTUAL_KEY) -> bool {
    matches!(
        key,
        VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT
    )
}

fn nav_modifiers(
    window: &WindowHost,
    node: NodeId,
    key: VIRTUAL_KEY,
    modifiers: Modifiers,
) -> Modifiers {
    let blocked = window
        .scene
        .as_ref()
        .and_then(|scene| scene.node(node))
        .is_some_and(|element| element.user_select() == UserSelectVal::None);
    if blocked && modifiers.shift() && is_nav_vkey(key) {
        Modifiers::new(
            false,
            modifiers.control(),
            modifiers.alt(),
            modifiers.meta(),
        )
    } else {
        modifiers
    }
}

/// 多行输入的视觉行导航键；其它键保持普通 keydown 路径。
const fn multiline_motion(key: VIRTUAL_KEY) -> Option<CaretMotion> {
    match key.0 {
        k if k == VK_UP.0 => Some(CaretMotion::Up),
        k if k == VK_DOWN.0 => Some(CaretMotion::Down),
        k if k == VK_PRIOR.0 => Some(CaretMotion::PageUp),
        k if k == VK_NEXT.0 => Some(CaretMotion::PageDown),
        k if k == VK_HOME.0 => Some(CaretMotion::LineStart),
        k if k == VK_END.0 => Some(CaretMotion::LineEnd),
        _ => None,
    }
}

/// 宿主虚拟键到物理 `Code` 的映射；其它键保留虚拟键值。
pub(in crate::host) const fn host_code(key: VIRTUAL_KEY) -> Code {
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
        k if k >= VK_NUMPAD0.0 && k <= VK_NUMPAD9.0 => Code::Digit((k - VK_NUMPAD0.0) as u8),
        0x70..=0x87 => Code::Function((key.0 - 0x6F) as u8),
        other => Code::Other(other as u32),
    }
}

/// runtime 结算后，宿主是否仍应执行自己的原生默认动作（滚动等）。
pub(in crate::host) fn key_default_blocked(report: &TurnReport) -> bool {
    !report.is_ok() || report.outcome().consumed() || report.outcome().prevent_default()
}
