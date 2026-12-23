//! 指针、键盘、快捷键与输入事件翻译。
//!
//! 负责鼠标按压/移动/离开与捕获、键盘默认动作、菜单快捷键遮蔽与 OLE 拖放
//! 消息路由。IME 组合翻译见 `host::ime`，辅助技术动作见
//! `host::accessibility`；输入前只重建场景、不呈现，命中的是当前滚动偏移
//! 对应的几何。

use super::*;

use crate::host::accessibility::commit_scene;
use crate::host::gpu::{PendingScene, request_repaint, schedule_motion_frame};
use crate::host::ime::{any_composition, focused_input, is_composing};

use zenui_presentation::SnapshotElement;
use zenui_render::{CaretMotion, UserSelectVal};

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
                let facts_changed = commit_scene(self, window, &snapshot, scene);
                schedule_motion_frame(window);
                if facts_changed {
                    // 事实处理器在输入前场景上提交了新状态；渲染路径不能
                    // 递归重入，只标记更新区域等下一次绘制。刚用的快照已经
                    // 过期，不能写回缓存并标记成当前 revision。
                    window.paint_requested = true;
                    request_repaint(window);
                    window.preserve_press_on_next_rebuild = false;
                    window.last_snapshot = None;
                    Ok(())
                } else {
                    window.snapshot_revision = self
                        .runtime
                        .presentation_revision_of(window.ctx)
                        .unwrap_or(window.snapshot_revision);
                    window.preserve_press_on_next_rebuild = false;
                    window.last_snapshot = Some(snapshot);
                    Ok(())
                }
            }
            Err(error) => {
                // 失败的批量 turn 可能已经推进过 revision（提交后再回滚）：
                // 不把缓存标记成最新，下一次绘制会重新读取快照。
                window.last_snapshot = Some(snapshot);
                Err(error)
            }
        }
    }

    /// 一次指针按下（鼠标回退路径）：主键按下。
    pub(super) fn pointer_pressed(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let sample = mouse_sample(PointerEventKind::Down, MouseButton::Primary, lparam, true);
        self.pointer_down(window, sample, true)
    }

    /// 旧的双击消息路径；计数由 runtime 按时间与距离合成，入口只保留兼容。
    pub(super) fn pointer_pressed_count(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
        _click_count: u8,
    ) -> Result<(), HostError> {
        self.pointer_pressed(window, lparam)
    }

    /// 鼠标次键/中键按下；不移动焦点。
    pub(super) fn pointer_button_pressed(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
        button: MouseButton,
    ) -> Result<(), HostError> {
        let sample = mouse_sample(PointerEventKind::Down, button, lparam, true);
        self.pointer_down(window, sample, false)
    }

    /// 一次指针按下：hover、pointerdown 事件、焦点/caret 与平台捕获。
    fn pointer_down(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
        focus: bool,
    ) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = Point::new(
            sample.physical.0 as f32 / scale,
            sample.physical.1 as f32 / scale,
        );
        window.pressed = None;
        window.text_drag = None;
        // 一次指针按下只属于一个窗口；其它窗口的按压瞬态立即结束。
        self.clear_pressed_except(window.ctx.key());
        window.char_suppression = None;
        window.hover_convergence.unlock_if_point_differs(point);
        window.pointer = Some(point);
        window.pointer_buttons = sample.buttons;
        window.pointer_id = sample.id;
        window.pointer_type = sample.pointer_type;
        window.paint_requested = true;

        // 覆盖层滚动条先于内容获得命中：拖动 thumb 或点击轨道只滚动，
        // 不移动焦点、不取消 IME 组合（ADR-0010：滚动永不提交或取消组合）。
        if let Some(bar) = window
            .scene
            .as_ref()
            .and_then(|scene| scene.scrollbar_at(point))
        {
            window.hovered = None;
            self.refresh_cursor(window);
            return self.scrollbar_pressed(window, bar, point);
        }

        // 指针操作会移动焦点或 caret；先结束任何组合，避免 preedit 跟随到别处。
        self.cancel_compositions(window)?;
        let input = pointer_input(window, &sample, point);
        let report = self.runtime.dispatch_pointer(input);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        // 平台捕获保证指针离开客户区后 up/cancel 仍回到本窗口；鼠标、笔与
        // 触控使用同一入口，宿主在 up/cancel/捕获丢失时释放。
        // 安全：捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
        // 在禁止重入的窗口里调用 SetCapture。
        self.without_routing(Some(window.hwnd()), |_| unsafe {
            SetCapture(window.hwnd());
        });

        // 指针处理器可能重挂载目标；焦点/caret 只落在最新场景中仍命中的启用元素上。
        let hit = window.scene.as_ref().and_then(|scene| {
            let node = scene.hit_test(point)?;
            let element = scene.node(node)?;
            let user_select = element.user_select();
            let caret = element.caret_index(point);
            let (word, line) = if matches!(user_select, UserSelectVal::None | UserSelectVal::All) {
                (None, None)
            } else {
                (
                    caret.and_then(|caret| scene.word_range(node, caret)),
                    caret.and_then(|caret| scene.line_range(node, caret)),
                )
            };
            Some((
                node,
                element.visual(),
                user_select,
                TextPressHint::new(caret, word, line),
            ))
        });
        let hit = hit.filter(|(node, _, _, _)| {
            !self
                .runtime
                .node_effectively_disabled(*node)
                .unwrap_or(true)
        });
        let Some((node, visual, user_select, hint)) = hit else {
            window.hovered = None;
            if focus {
                let report = self
                    .runtime
                    .blur_in_with_origin(
                        window.ctx,
                        zenui_runtime::FocusOrigin::Pointer(Some(sample.pointer_type)),
                    )
                    .map_err(HostError::WindowState)?;
                self.surface_report(Some(window.ctx.key()), &report);
            }
            self.refresh_cursor(window);
            return Ok(());
        };
        window.hovered = Some(node);
        if focus {
            // 按下与 headless 共用 Press Intent：最近可聚焦祖先获得焦点，
            // text-input 使用场景算出的字符偏移放置 caret；禁用目标不会走到这里。
            let raw_modifiers = pointer_modifiers();
            let press_modifiers =
                if visual == Visual::TextInput && user_select == UserSelectVal::None {
                    Modifiers::new(
                        false,
                        raw_modifiers.control(),
                        raw_modifiers.alt(),
                        raw_modifiers.meta(),
                    )
                } else {
                    raw_modifiers
                };
            let press = self.runtime.dispatch_intent(Intent::press_with_pointer(
                node,
                hint,
                press_modifiers,
                Some(sample.pointer_type),
            ));
            let press_reveal = press
                .as_ref()
                .is_ok_and(|report| report.reveal().needs_reveal());
            self.surface_turn_report(Some(window.ctx.key()), &press);
            ignore_expected_dispatch(press)?;
            if visual == Visual::TextInput {
                window.reveal_requested |= press_reveal;
                match user_select {
                    UserSelectVal::None => {}
                    UserSelectVal::All if !raw_modifiers.shift() => {
                        let select_report = self.runtime.select_all_node(node);
                        window.reveal_requested |= select_report
                            .as_ref()
                            .is_ok_and(|report| report.reveal().needs_reveal());
                        self.surface_turn_report(Some(window.ctx.key()), &select_report);
                        ignore_expected_dispatch(select_report)?;
                    }
                    _ => {
                        // 文本输入按下后进入拖选：后续同主键移动按场景 caret
                        // 扩展 selection，抬起/取消清除。
                        window.text_drag = Some(node);
                    }
                }
            }
            // 按压目标是路由后的最近 click 元素，而不是命中的内层子节点；
            // 松开时 runtime 按同一目标合成 click。
            window.pressed = self.runtime.click_target(node).ok().flatten();
        }
        self.refresh_cursor(window);
        Ok(())
    }

    /// 指针移动：更新悬停目标并路由 pointermove；按住时离开原目标会清除按住状态。
    pub(super) fn pointer_moved(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let sample = mouse_sample(PointerEventKind::Move, MouseButton::Primary, lparam, false);
        self.pointer_move(window, sample)
    }

    fn pointer_move(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
    ) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = Point::new(
            sample.physical.0 as f32 / scale,
            sample.physical.1 as f32 / scale,
        );
        window.hover_convergence.unlock_if_point_differs(point);
        window.pointer = Some(point);
        window.pointer_buttons = sample.buttons;
        self.arm_leave_tracking(window);
        if window.scrollbar_drag.is_some() {
            self.refresh_cursor(window);
            return self.drag_scrollbar(window, point);
        }
        // 拖选的 caret 必须来自最新已提交场景：按下/上一次移动可能已推进
        // 编辑器位置，而窗口尚未重绘。
        if window.text_drag.is_some() {
            self.refresh_input_scene(window)?;
        }

        let input = pointer_input(window, &sample, point);
        let report = self.runtime.dispatch_pointer(input);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        window.paint_requested |= reveal;

        let mut hovered = window
            .scene
            .as_ref()
            .and_then(|scene| hover_at(scene, point))
            .filter(|node| {
                !self
                    .runtime
                    .node_effectively_disabled(*node)
                    .unwrap_or(true)
            });
        // 静止指针已在同键下锁定悬停振荡时，重复到达的同像素 WM_MOUSEMOVE 不得重新翻转 hover；
        // 若环境或坐标已变化，则立即解除旧锁。
        if let (Some(snapshot), Some(viewport)) =
            (window.last_snapshot.as_ref(), window.last_viewport)
        {
            let sig = window_non_pointer_env_sig(
                window,
                snapshot,
                self.direction,
                self.system_preferences,
            );
            let key = HoverConvergenceKey::new(point, snapshot.revision(), viewport, sig);
            window.hover_convergence.unlock_if_key_differs(key);
            if let Some(locked) = window.hover_convergence.locked_hover_for(key) {
                hovered = locked;
            }
        }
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
        if changed {
            window.paint_requested = true;
        }
        self.forward_long_press_menu(window);
        self.refresh_cursor(window);
        Ok(())
    }

    /// 指针离开客户区：清除悬停并派发 leave；按住目标由松开或捕获丢失结束。
    pub(super) fn pointer_left(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let position = window.pointer.unwrap_or(Point::ZERO);
        let mut input = PointerInput::new(
            PointerEventKind::Leave,
            1,
            PointerType::Mouse,
            zenui_runtime::Point::new(position.x, position.y),
        )
        .with_modifiers(pointer_modifiers());
        input = input.with_window(WindowTarget::new(
            window.ctx.runtime_id(),
            window.ctx.activation_id(),
        ));
        let report = self.runtime.dispatch_pointer(input);
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.tracking_leave = false;
        window.pointer = None;
        window.pointer_buttons = PointerButtons::NONE;
        window.hover_convergence.reset();
        if window.hovered.take().is_some() {
            window.paint_requested = true;
        }
        self.refresh_cursor(window);
        Ok(())
    }

    /// 左键松开（鼠标回退路径）。
    pub(super) fn pointer_released(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let sample = mouse_sample(PointerEventKind::Up, MouseButton::Primary, lparam, false);
        self.pointer_up(window, sample)
    }

    /// 次键/中键松开；鼠标回退路径的上下文菜单由默认窗口过程生成。
    pub(super) fn pointer_button_released(
        &mut self,
        window: &mut WindowHost,
        lparam: LPARAM,
        button: MouseButton,
    ) -> Result<(), HostError> {
        let sample = mouse_sample(PointerEventKind::Up, button, lparam, false);
        self.pointer_up(window, sample)
    }

    fn pointer_up(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
    ) -> Result<(), HostError> {
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let point = Point::new(
            sample.physical.0 as f32 / scale,
            sample.physical.1 as f32 / scale,
        );
        window.hover_convergence.unlock_if_point_differs(point);
        window.pointer = Some(point);
        window.pointer_buttons = sample.buttons;
        if window.scrollbar_drag.take().is_some() {
            // 松开只结束拖动：不激活指针下的元素，也不改焦点。
            window.release_capture = true;
            window.hovered = window
                .scene
                .as_ref()
                .and_then(|scene| hover_at(scene, point));
            window.paint_requested = true;
            self.refresh_cursor(window);
            return Ok(());
        }
        if sample.kind == PointerEventKind::Cancel {
            return self.pointer_cancelled(window, sample);
        }
        let input = pointer_input(window, &sample, point);
        let report = self.runtime.dispatch_pointer(input);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        // 捕获释放在窗口过程借出宿主之后进行：`ReleaseCapture` 会同步送达
        // `WM_CAPTURECHANGED`，嵌套的 `with_host` 不能与外层 `&mut Host` 重叠。
        window.release_capture = true;
        window.paint_requested = true;
        window.pressed = None;
        window.text_drag = None;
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
        self.forward_long_press_menu(window);
        self.refresh_cursor(window);
        Ok(())
    }

    /// 指针交互取消：路由 pointercancel、释放捕获并清除按压视觉。
    fn pointer_cancelled(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
    ) -> Result<(), HostError> {
        let position = window.pointer.unwrap_or(Point::ZERO);
        let input = PointerInput::new(
            PointerEventKind::Cancel,
            sample.id,
            sample.pointer_type,
            zenui_runtime::Point::new(position.x, position.y),
        )
        .with_modifiers(pointer_modifiers())
        .with_hit_path(pointer_hit_path(window, position))
        .with_window(WindowTarget::new(
            window.ctx.runtime_id(),
            window.ctx.activation_id(),
        ));
        let report = self.runtime.dispatch_pointer(input);
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.pressed = None;
        window.text_drag = None;
        window.pointer_buttons = PointerButtons::NONE;
        window.release_capture = true;
        window.paint_requested = true;
        self.forward_long_press_menu(window);
        self.refresh_cursor(window);
        Ok(())
    }

    /// 把 long-press 默认动作排队的菜单锚点交回现有 `WM_CONTEXTMENU` 路径。
    ///
    /// 运行时只记录请求；这里补发一条带屏幕坐标的消息，节点菜单、窗口
    /// 回退与 presenter 仍由同一个窗口过程入口决定，不会重复派发
    /// contextmenu 处理器。
    pub(super) fn forward_long_press_menu(&mut self, window: &mut WindowHost) {
        let Some(request) = self.runtime.take_long_press_menu(window.ctx) else {
            return;
        };
        let scale = window
            .scene
            .as_ref()
            .map_or(1.0, |scene| scene.viewport().scale());
        let physical = (
            (request.position().x() * scale).round() as i32,
            (request.position().y() * scale).round() as i32,
        );
        let screen = client_to_screen(window.hwnd(), physical);
        post_context_menu(window.hwnd(), screen);
    }

    /// 一条 `WM_POINTER*` 消息：鼠标、笔与触控共享统一指针路径。
    pub(super) fn pointer_message(
        &mut self,
        window: &mut WindowHost,
        message: u32,
        wparam: WPARAM,
    ) -> Result<(), HostError> {
        let pointer_id = (wparam.0 & 0xFFFF) as u32;
        let kind = match message {
            WM_POINTERDOWN => PointerEventKind::Down,
            WM_POINTERUPDATE => PointerEventKind::Move,
            WM_POINTERUP => PointerEventKind::Up,
            WM_POINTERENTER => PointerEventKind::Enter,
            WM_POINTERLEAVE => PointerEventKind::Leave,
            _ => return Ok(()),
        };
        if kind == PointerEventKind::Leave {
            return self.pointer_left(window);
        }
        // WM_POINTERENTER 与随后的 update 一样只更新命中路径。
        let kind = if kind == PointerEventKind::Enter {
            PointerEventKind::Move
        } else {
            kind
        };
        let Some(sample) = self.os_pointer_sample(window, pointer_id, kind) else {
            // 指针在消息派发前已经结束；这是一次正常竞态。
            return Ok(());
        };
        let secondary_up =
            sample.kind == PointerEventKind::Up && sample.button == Some(MouseButton::Secondary);
        let screen = secondary_up.then(|| client_to_screen(window.hwnd(), sample.physical));
        let result = match sample.kind {
            PointerEventKind::Down => self.pointer_down(window, sample, true),
            PointerEventKind::Move | PointerEventKind::Enter => self.pointer_move(window, sample),
            PointerEventKind::Up | PointerEventKind::Cancel => self.pointer_up(window, sample),
            PointerEventKind::Leave => self.pointer_left(window),
            PointerEventKind::LostCapture => Ok(()),
        };
        result?;
        // 次键松开补发一次节点上下文菜单；键盘与鼠标回退路径仍由窗口过程
        // 的 WM_CONTEXTMENU 处理，避免重复菜单。
        if let Some(screen) = screen {
            post_context_menu(window.hwnd(), screen);
        }
        Ok(())
    }

    /// 从平台查询一次指针样本；测试构建优先使用注入值。
    fn os_pointer_sample(
        &self,
        window: &WindowHost,
        pointer_id: u32,
        kind: PointerEventKind,
    ) -> Option<PointerSample> {
        #[cfg(test)]
        if let Some(test) = window.test_pointer {
            return Some(PointerSample {
                kind,
                id: pointer_id,
                pointer_type: test.pointer_type,
                primary: test.primary,
                physical: (test.physical_x, test.physical_y),
                button: test.button,
                buttons: test.buttons,
                pressure: test.pressure,
            });
        }
        let mut info = POINTER_INFO::default();
        // 安全：结构由本地值初始化；失败说明指针已经结束，丢弃消息。
        unsafe { GetPointerInfo(pointer_id, &mut info) }.ok()?;
        let pointer_type = if info.pointerType == PT_PEN {
            PointerType::Pen
        } else if info.pointerType == PT_TOUCH {
            PointerType::Touch
        } else {
            PointerType::Mouse
        };
        let primary = info.pointerFlags.0 & POINTER_FLAG_PRIMARY.0 != 0;
        let in_contact = info.pointerFlags.0 & POINTER_FLAG_INCONTACT.0 != 0;
        let buttons = PointerButtons::new(
            info.pointerFlags.0 & POINTER_FLAG_FIRSTBUTTON.0 != 0,
            info.pointerFlags.0 & POINTER_FLAG_SECONDBUTTON.0 != 0,
            info.pointerFlags.0 & POINTER_FLAG_THIRDBUTTON.0 != 0,
        );
        let button = match info.ButtonChangeType {
            POINTER_CHANGE_FIRSTBUTTON_DOWN | POINTER_CHANGE_FIRSTBUTTON_UP => {
                Some(MouseButton::Primary)
            }
            POINTER_CHANGE_SECONDBUTTON_DOWN | POINTER_CHANGE_SECONDBUTTON_UP => {
                Some(MouseButton::Secondary)
            }
            POINTER_CHANGE_THIRDBUTTON_DOWN | POINTER_CHANGE_THIRDBUTTON_UP => {
                Some(MouseButton::Middle)
            }
            _ => None,
        };
        let pressure = match pointer_type {
            PointerType::Pen => {
                pen_pressure(pointer_id).unwrap_or(if in_contact { 1.0 } else { 0.0 })
            }
            PointerType::Touch => {
                touch_pressure(pointer_id).unwrap_or(if in_contact { 1.0 } else { 0.0 })
            }
            PointerType::Mouse => {
                if buttons.is_empty() {
                    0.0
                } else {
                    1.0
                }
            }
        };
        // 深入像素坐标换到客户区；DPI 由场景 scale 在调用方统一换算。
        let mut screen = info.ptPixelLocation;
        // 安全：screen 是本地输出缓冲；hwnd 由窗口条目持有。
        unsafe {
            let _ = ScreenToClient(window.hwnd(), &mut screen);
        }
        let cancel = info.pointerFlags.0 & POINTER_FLAG_CANCELED.0 != 0;
        let kind = if cancel {
            PointerEventKind::Cancel
        } else {
            kind
        };
        Some(PointerSample {
            kind,
            id: pointer_id,
            pointer_type,
            primary,
            physical: (screen.x, screen.y),
            button,
            buttons,
            pressure,
        })
    }

    /// `WM_POINTERWHEEL`/`WM_POINTERHWHEEL`：滚轮增量换算成逻辑刻度后路由。
    pub(super) fn pointer_wheel(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        message: u32,
    ) -> Result<(), HostError> {
        let delta = ((wparam.0 >> 16) as u16) as i16;
        if delta == 0 || !self.window_accepts_host_input(window) {
            return Ok(());
        }
        let pointer_id = (wparam.0 & 0xFFFF) as u32;
        let point = self
            .os_pointer_sample(window, pointer_id, PointerEventKind::Move)
            .map(|sample| {
                let scale = window
                    .scene
                    .as_ref()
                    .map_or(1.0, |scene| scene.viewport().scale());
                Point::new(
                    sample.physical.0 as f32 / scale,
                    sample.physical.1 as f32 / scale,
                )
            })
            .or(window.pointer)
            .unwrap_or(Point::ZERO);
        let wheel = if message == WM_POINTERHWHEEL {
            WheelDelta::new(f32::from(delta) / 120.0, 0.0)
        } else {
            WheelDelta::new(0.0, f32::from(delta) / 120.0)
        };
        if self.dispatch_wheel_event(window, wheel, point)? {
            if message == WM_POINTERWHEEL {
                self.apply_wheel_delta(window, point, delta)?;
            } else {
                self.apply_horizontal_wheel_delta(window, point, delta)?;
            }
        }
        Ok(())
    }

    /// 宿主默认滚轮动作之前的 typed wheel 事件；返回是否应执行滚动默认。
    pub(super) fn dispatch_wheel_event(
        &mut self,
        window: &mut WindowHost,
        delta: WheelDelta,
        point: Point,
    ) -> Result<bool, HostError> {
        let mut input = WheelInput::new(delta, zenui_runtime::Point::new(point.x, point.y))
            .with_modifiers(pointer_modifiers())
            .with_hit_path(pointer_hit_path(window, point))
            .with_window(WindowTarget::new(
                window.ctx.runtime_id(),
                window.ctx.activation_id(),
            ));
        let _ = &mut input;
        let report = self.runtime.dispatch_wheel(input);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        let blocked = report
            .as_ref()
            .is_ok_and(|report| report.outcome().consumed() || report.outcome().prevent_default())
            || report.is_err();
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        Ok(!blocked)
    }

    /// 宿主当前是否接受这个窗口的指针、键盘或 UIA 输入。
    pub(super) fn window_accepts_host_input(&self, window: &WindowHost) -> bool {
        !window.close_requested && window.enabled && self.runtime.window_accepts_input(window.ctx)
    }

    /// 捕获丢失（例如系统抢走指针）：结束按压与 thumb 拖动，释放 runtime 捕获。
    pub(super) fn capture_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let drag = window.scrollbar_drag.take().is_some();
        let pressed = window.pressed.take().is_some();
        window.pointer_buttons = PointerButtons::NONE;
        if pressed {
            let sample = PointerSample {
                kind: PointerEventKind::Cancel,
                id: window.pointer_id,
                pointer_type: window.pointer_type,
                primary: true,
                physical: (0, 0),
                button: None,
                buttons: PointerButtons::NONE,
                pressure: 0.0,
            };
            let _ = self.pointer_cancelled(window, sample);
        }
        let _ = self.runtime.release_pointer_capture_of(window.ctx);
        if pressed || drag {
            window.paint_requested = true;
        }
        self.refresh_cursor(window);
        Ok(())
    }

    /// 焦点丢失：清除按住瞬态、thumb 拖动与组合，并让下一帧不再绘制按下状态。
    pub(super) fn focus_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.char_suppression = None;
        // 失焦后 Alt 的按下状态不再可信；助记符不能停在显示状态。
        if window.access_keys_visible {
            window.access_keys_visible = false;
            window.paint_requested = true;
            bump_env_generation(window);
        }
        let was_dragging = window.scrollbar_drag.take().is_some();
        let was_pressed = window.pressed.take().is_some();
        if was_pressed || was_dragging {
            window.release_capture = true;
        }
        let _ = self.runtime.release_pointer_capture_of(window.ctx);
        window.pointer_buttons = PointerButtons::NONE;
        let cancelled = self.cancel_compositions(window)?;
        if cancelled || was_pressed || was_dragging {
            window.paint_requested = true;
        }
        self.refresh_cursor(window);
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
    pub(super) fn key_up(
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
    pub(super) fn system_key_down(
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
    pub(super) fn system_key_up(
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
    pub(super) fn system_key_down_full(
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
    pub(super) fn key_down_with(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
    ) -> Result<TurnReport, HostError> {
        self.key_down_full(window, key, shift, control, false)
    }

    #[cfg(test)]
    pub(super) fn key_down_full(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
        shift: bool,
        control: bool,
        repeat: bool,
    ) -> Result<TurnReport, HostError> {
        self.key_down_full_with_meta(window, key, shift, control, false, repeat)
    }

    pub(super) fn key_down_full_with_meta(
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
                EditorAction::Copy => self.copy_selection(&snapshot, focused),
                EditorAction::Paste => self.paste_text(window, focused)?,
                EditorAction::Cut => self.cut_selection(window, &snapshot, focused)?,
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

    pub(super) fn dispatch_key_intent(
        &mut self,
        window: &WindowHost,
        key: Key,
        code: Code,
        repeat: bool,
        modifiers: Modifiers,
    ) -> Result<TurnReport, HostError> {
        self.dispatch_key_intent_with_caret(window, key, code, repeat, modifiers, None)
    }

    pub(super) fn dispatch_keyup_intent(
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
        let hit = scene
            .scrollbar_at(point)
            .is_none()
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

    /// 按窗口宿主的禁用与覆盖层滚动条优先语义计算指定坐标的悬停命中目标。
    pub(super) fn hover_hit_at(&self, scene: &Scene, point: Point) -> Option<NodeId> {
        let hit = scene
            .scrollbar_at(point)
            .is_none()
            .then(|| scene.hit_test(point))
            .flatten();
        hit.filter(|node| self.is_valid_hover_target(scene, *node))
    }

    /// 节点在场景中存在且未被运行时/快照禁用时，允许保持悬停目标身份。
    pub(super) fn is_valid_hover_target(&self, scene: &Scene, node: NodeId) -> bool {
        scene.node(node).is_some_and(|element| !element.disabled())
            && !self.runtime.node_effectively_disabled(node).unwrap_or(true)
    }

    /// 判断新场景下 capture-based 的按压目标是否已失效或离开按压路由目标。
    pub(super) fn is_press_cleared(
        &self,
        window: &WindowHost,
        scene: &Scene,
        point: Point,
        clear_press: bool,
    ) -> bool {
        let hit = scene
            .scrollbar_at(point)
            .is_none()
            .then(|| scene.hit_test(point))
            .flatten();
        let press_stale = window.pressed.is_some_and(|pressed| {
            scene.node(pressed).is_none_or(|element| element.disabled())
                || self
                    .runtime
                    .node_effectively_disabled(pressed)
                    .unwrap_or(true)
        });
        press_stale
            || (clear_press
                && window.pressed.is_some_and(|pressed| {
                    hit.and_then(|hit| self.runtime.click_target(hit).ok().flatten())
                        != Some(pressed)
                }))
    }

    /// 用新场景重新命中最后的指针位置；返回是否需要按新瞬态重建。
    ///
    /// `clear_press` 为 false 时保留 capture-based 的按压目标，用于滚动触发
    /// 的重建：滚动不按新的 hover 重新评估按压，松开时仍按命中结果决定激活。
    /// 但目标在最新场景中已经不存在、被禁用或已卸载时，按压必须立即清除，
    /// 与是否由滚动触发无关。
    #[cfg(test)]
    pub(super) fn revalidate_pointer(
        &mut self,
        window: &mut WindowHost,
        scene: &Scene,
        clear_press: bool,
    ) -> bool {
        let Some(point) = window.pointer else {
            return false;
        };
        let enabled = self.hover_hit_at(scene, point);
        let hover_changed = enabled != window.hovered;
        let press_cleared = self.is_press_cleared(window, scene, point, clear_press);
        if !hover_changed && !press_cleared {
            return false;
        }
        window.hovered = enabled;
        if press_cleared {
            window.pressed = None;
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
                clear_drag_hover(window);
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
                    clear_drag_hover(window);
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

    /// 取走 OLE target 排队的悬停与路径；悬停只更新呈现瞬态，一次 drop
    /// 只运行一次处理器。
    pub(super) fn drain_drop(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let (hover, paths) = match window.drop_target.as_ref() {
            Some(target) => (target.take_hover(), target.take_pending()),
            None => (None, None),
        };
        if let Some(hover) = hover {
            apply_drag_hover(window, hover);
        }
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

/// 把 OLE 拖放悬停点换算成场景命中的元素；节点变化推进环境代际并重绘。
///
/// OLE 点是屏幕物理坐标；场景命中使用窗口逻辑坐标。命中排除覆盖式
/// 滚动条与禁用元素，和普通 hover 一致。
pub(super) fn apply_drag_hover(window: &mut WindowHost, hover: Option<(i32, i32)>) {
    let target = hover.and_then(|(x, y)| {
        let scene = window.scene.as_ref()?;
        let scale = scene.viewport().scale();
        let mut point = POINT { x, y };
        // 安全：hwnd 由窗口条目持有；point 是本地缓冲。
        if !unsafe { ScreenToClient(window.hwnd(), &mut point) }.as_bool() {
            return None;
        }
        let point = Point::new(point.x as f32 / scale, point.y as f32 / scale);
        hover_at(scene, point)
    });
    if window.drag_over == target {
        return;
    }
    window.drag_over = target;
    bump_env_generation(window);
    window.paint_requested = true;
}

/// 撤销拖放目标时清除悬停瞬态，避免隐藏后的旧高亮留在场景里。
fn clear_drag_hover(window: &mut WindowHost) {
    if window.drag_over.take().is_some() {
        bump_env_generation(window);
        window.paint_requested = true;
    }
}

/// 唤醒窗口的 UI 线程，drain OLE drop target 排队的路径。
pub(crate) fn post_drop_drain(hwnd: HWND) -> bool {
    // 安全：HWND 由窗口条目持有；消息只排队，不跨线程解引用。
    unsafe { PostMessageW(Some(hwnd), host_message::DROP, WPARAM(0), LPARAM(0)).is_ok() }
}

/// 指针下的悬停目标；覆盖层滚动条优先，落在它上面时没有元素 hover。
pub(super) fn hover_at(scene: &Scene, point: Point) -> Option<NodeId> {
    if scene.scrollbar_at(point).is_some() {
        return None;
    }
    let node = scene.hit_test(point)?;
    (!scene.node(node)?.disabled()).then_some(node)
}

/// 快照中从根到目标节点的路径；目标不在快照中时返回空。
pub(super) fn node_path(snapshot: &PresentationSnapshot, target: Option<NodeId>) -> Vec<NodeId> {
    fn find_node(node: &SnapshotNode, target: NodeId, path: &mut Vec<NodeId>) -> bool {
        let SnapshotNode::Element(element) = node else {
            return false;
        };
        path.push(element.id());
        if element.id() == target
            || element
                .children()
                .any(|child| find_node(child, target, path))
        {
            return true;
        }
        path.pop();
        false
    }

    let Some(target) = target else {
        return Vec::new();
    };
    let mut path = Vec::new();
    if snapshot
        .roots()
        .iter()
        .any(|node| find_node(node, target, &mut path))
    {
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
            | DispatchError::StaleNode(_)
            | DispatchError::Inert(_)
            | DispatchError::TargetClosed,
        ) => Ok(()),
        Err(error) => Err(HostError::Input(error)),
    }
}

fn current_meta_modifier() -> bool {
    // 安全：GetKeyState 只查询本线程最近一条消息的按键状态。
    unsafe { GetKeyState(i32::from(VK_LWIN.0)) < 0 || GetKeyState(i32::from(VK_RWIN.0)) < 0 }
}

/// 指针激活时的修饰键快照；与 keydown 使用同一份 `GetKeyState` 语义。
pub(super) fn pointer_modifiers() -> Modifiers {
    // 安全：GetKeyState 只查询本线程最近一条消息的修饰键状态。
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
    let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
    let alt = unsafe { GetKeyState(i32::from(VK_MENU.0)) } < 0;
    let meta = current_meta_modifier();
    Modifiers::new(shift, control, alt, meta)
}

#[cfg(test)]
pub(super) fn pointer_point(lparam: LPARAM, scale: f32) -> Point {
    let x = (lparam.0 & 0xffff) as u16 as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as f32;
    Point::new(x / scale, y / scale)
}

/// 指针消息的物理客户区坐标；与 LPARAM 的打包格式一致。
pub(super) fn lparam_point(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xffff) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32;
    (x, y)
}

/// 客户区物理坐标换算成屏幕坐标，供 WM_CONTEXTMENU 使用。
fn client_to_screen(hwnd: HWND, physical: (i32, i32)) -> (i32, i32) {
    let mut point = POINT {
        x: physical.0,
        y: physical.1,
    };
    // 安全：point 是本地输入输出缓冲；hwnd 由窗口条目持有。
    if unsafe { ClientToScreen(hwnd, &mut point) }.as_bool() {
        (point.x, point.y)
    } else {
        physical
    }
}

/// 以屏幕坐标补发一条 `WM_CONTEXTMENU`；节点菜单与键盘路径共用窗口过程入口。
fn post_context_menu(hwnd: HWND, screen: (i32, i32)) {
    let packed = LPARAM((screen.0 as isize & 0xffff) | ((screen.1 as isize & 0xffff) << 16));
    // 安全：消息只排队，不跨线程解引用 HWND。
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CONTEXTMENU, WPARAM(hwnd.0 as usize), packed);
    }
}

/// 一次统一指针样本；平台消息与鼠标回退路径都先换算到它。
pub(super) struct PointerSample {
    kind: PointerEventKind,
    id: u32,
    pointer_type: PointerType,
    primary: bool,
    physical: (i32, i32),
    button: Option<MouseButton>,
    buttons: PointerButtons,
    pressure: f32,
}

/// 鼠标消息的样本：按键状态来自线程输入状态，`button` 是本次变化的键。
fn mouse_sample(
    kind: PointerEventKind,
    button: MouseButton,
    lparam: LPARAM,
    _pressing: bool,
) -> PointerSample {
    // 安全：GetKeyState 只查询本线程最近一条输入消息的按键状态。
    let (left, right, middle) = unsafe {
        (
            GetKeyState(i32::from(VK_LBUTTON.0)) < 0,
            GetKeyState(i32::from(VK_RBUTTON.0)) < 0,
            GetKeyState(i32::from(VK_MBUTTON.0)) < 0,
        )
    };
    let raw = PointerButtons::new(left, right, middle);
    let set = |down: bool| match button {
        MouseButton::Primary => PointerButtons::new(down, raw.secondary(), raw.middle()),
        MouseButton::Secondary => PointerButtons::new(raw.primary(), down, raw.middle()),
        MouseButton::Middle => PointerButtons::new(raw.primary(), raw.secondary(), down),
        MouseButton::Other => raw,
    };
    let buttons = match kind {
        PointerEventKind::Down => set(true),
        PointerEventKind::Up => set(false),
        _ => raw,
    };
    PointerSample {
        kind,
        id: 1,
        pointer_type: PointerType::Mouse,
        primary: true,
        physical: lparam_point(lparam),
        button: Some(button),
        buttons,
        pressure: if buttons.primary() || buttons.secondary() || buttons.middle() {
            1.0
        } else {
            0.0
        },
    }
}

/// 场景命中链换算成输入契约的 `HitPath`；没有命中时返回 `None`。
pub(super) fn pointer_hit_path(
    window: &WindowHost,
    point: Point,
) -> Option<zenui_runtime::HitPath> {
    let scene = window.scene.as_ref()?;
    let chain = scene.hit_chain(point)?;
    Some(zenui_runtime::HitPath::new(
        chain
            .levels()
            .iter()
            .map(|level| {
                let rect = level.rect();
                let clip = level.clip();
                let (local_w, local_h) = level.local_size();
                zenui_runtime::HitLevel::new(
                    level.node(),
                    zenui_runtime::Rect::new(rect.x, rect.y, rect.width, rect.height),
                )
                .with_local_size(local_w, local_h)
                .with_inv_world_transform(level.inv_world_transform())
                .with_clip(
                    clip.map(|clip| {
                        zenui_runtime::Rect::new(clip.x, clip.y, clip.width, clip.height)
                    }),
                )
                .with_scroll_offset(level.scroll_offset())
                .with_scroll_x_offset(level.scroll_x_offset())
            })
            .collect(),
    ))
}

fn pointer_input(window: &WindowHost, sample: &PointerSample, point: Point) -> PointerInput {
    let caret = (sample.kind == PointerEventKind::Move)
        .then_some(window.text_drag)
        .flatten()
        .and_then(|node| window.scene.as_ref()?.node(node)?.caret_index(point));
    PointerInput::new(
        sample.kind,
        sample.id,
        sample.pointer_type,
        zenui_runtime::Point::new(point.x, point.y),
    )
    .with_button(sample.button)
    .with_buttons(sample.buttons)
    .with_pressure(sample.pressure)
    .with_primary(sample.primary)
    .with_caret(caret)
    .with_modifiers(pointer_modifiers())
    .with_hit_path(pointer_hit_path(window, point))
    .with_window(WindowTarget::new(
        window.ctx.runtime_id(),
        window.ctx.activation_id(),
    ))
}

fn pen_pressure(pointer_id: u32) -> Option<f32> {
    let mut pen = POINTER_PEN_INFO::default();
    // 安全：结构由本地值初始化；失败时回退到接触状态。
    unsafe { GetPointerPenInfo(pointer_id, &mut pen) }.ok()?;
    Some((pen.pressure as f32 / 1024.0).clamp(0.0, 1.0))
}

fn touch_pressure(pointer_id: u32) -> Option<f32> {
    let mut touch = POINTER_TOUCH_INFO::default();
    // 安全：结构由本地值初始化；失败时回退到接触状态。
    unsafe { GetPointerTouchInfo(pointer_id, &mut touch) }.ok()?;
    Some((touch.pressure as f32 / 1024.0).clamp(0.0, 1.0))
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
        k if k >= VK_NUMPAD0.0 && k <= VK_NUMPAD9.0 => Code::Digit((k - VK_NUMPAD0.0) as u8),
        0x70..=0x87 => Code::Function((key.0 - 0x6F) as u8),
        other => Code::Other(other as u32),
    }
}

/// runtime 结算后，宿主是否仍应执行自己的原生默认动作（滚动等）。
pub(super) fn key_default_blocked(report: &TurnReport) -> bool {
    !report.is_ok() || report.outcome().consumed() || report.outcome().prevent_default()
}
