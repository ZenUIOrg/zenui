//! 指针、键盘、快捷键与输入事件翻译。
//!
//! 负责鼠标按压/移动/离开与捕获、键盘默认动作、菜单快捷键遮蔽与 OLE 拖放
//! 消息路由。IME 组合翻译见 `host::ime`，辅助技术动作见
//! `host::accessibility`；输入前只重建场景、不呈现，命中的是当前滚动偏移
//! 对应的几何。

use super::*;

use crate::host::accessibility::commit_scene;
use crate::host::gpu::{PendingScene, request_repaint, schedule_motion_frame};
use crate::host::ime::{any_composition, focused_input};

use zenui_render::UserSelectVal;

mod keyboard;

pub(super) use self::keyboard::{CharSuppression, host_key};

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
        let target_size = client_size(window.hwnd())?;
        let result = self.apply_row_windows(window, &mut snapshot, pending, target_size);
        match result {
            Ok(scene) => {
                let facts_changed = commit_scene(self, window, &snapshot, scene);
                schedule_motion_frame(self, window);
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
        if let Some(drag) = window.scrollbar_drag {
            // 拖动滚动条期间忽略其它指针（多指触控/笔）与次键/中键，避免劫持或破坏当前拖动；
            // 若同一主指针再次按下（此前抬起消息遗失），先中止旧拖动并安排释放旧捕获。
            if drag.pointer_id != sample.id || !focus {
                return Ok(());
            }
            self.abort_scrollbar_drag(window);
            window.release_capture = true;
        }
        let point = logical_point(window, sample.physical);
        let other_text_drag = window
            .text_drag
            .is_some_and(|drag| drag.pointer_id != sample.id);
        // 另一指针正在拖选文本时，任何并发指针（含另一设备的 primary 触控/笔）不得抢夺焦点、
        // 清空活动拖选或接管捕获，与 runtime 的单归属 `TextPress` 契约严格一致。
        let focus = focus && !other_text_drag;
        let takes_capture = focus || (!other_text_drag && sample.primary);
        if focus && window.window_focused {
            self.reset_caret_blink(window);
        }
        if focus {
            window.pressed = None;
            window.text_drag = None;
            // 一次主指针按下只属于一个窗口；其它窗口的按压与拖选瞬态立即结束。
            self.clear_pressed_except(window.ctx.key());
            window.pointer_id = sample.id;
            window.pointer_type = sample.pointer_type;
        } else if takes_capture {
            window.pressed = None;
            window.pointer_id = sample.id;
            window.pointer_type = sample.pointer_type;
        }
        if takes_capture {
            window.char_suppression = None;
            window.hover_convergence.unlock_if_point_differs(point);
            window.pointer = Some(point);
            window.pointer_buttons = sample.buttons;
            window.paint_requested = true;
        }

        // 覆盖层滚动条先于内容获得命中：仅主指针/主键拖动 thumb 或点击轨道，次键/中键
        // 在覆盖层上也不得穿透到底下内容；滚动不移动焦点、不取消 IME 组合。
        if takes_capture
            && let Some(bar) = window
                .scene
                .as_ref()
                .and_then(|scene| scene.scrollbar_at(point))
        {
            window.hovered = None;
            self.refresh_cursor(window);
            if !focus {
                return Ok(());
            }
            return self.scrollbar_pressed(window, bar, point, sample.id);
        }

        // 指针操作会移动焦点或 caret；仅接管输入的指针先结束组合，避免并发次触点破坏进行中组合。
        if takes_capture {
            self.cancel_compositions(window)?;
        }
        let input = pointer_input(window, &sample, point);
        let report = self.runtime.dispatch_pointer(input);
        let reveal = report
            .as_ref()
            .is_ok_and(|report| report.reveal().needs_reveal());
        self.surface_turn_report(Some(window.ctx.key()), &report);
        ignore_expected_dispatch(report)?;
        window.reveal_requested |= reveal;
        // 平台捕获仅由接管交互的主指针建立，与 up/cancel 的归属释放严格对称，避免孤立非主触点泄漏捕获。
        if takes_capture {
            // 安全：捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
            // 在禁止重入的窗口里调用 SetCapture。
            window.release_capture = false;
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
        } else {
            return Ok(());
        }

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
                    scene.word_range_at_point(node, point),
                    scene.paragraph_range_at_point(node, point),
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
            let press = self.runtime.dispatch_intent(Intent::press_with_pointer_id(
                node,
                hint,
                press_modifiers,
                Some(sample.pointer_type),
                Some(sample.id),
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
                        // 扩展 selection，抬起/取消/失焦/失捕清除。
                        window.text_drag = Some(TextDrag {
                            node,
                            pointer_id: sample.id,
                        });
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
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        let sample = mouse_move_sample(wparam, lparam);
        self.pointer_move(window, sample)
    }

    fn pointer_move(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
    ) -> Result<(), HostError> {
        if window
            .scrollbar_drag
            .is_some_and(|drag| drag.pointer_id != sample.id)
        {
            return Ok(());
        }
        let point = logical_point(window, sample.physical);
        if window
            .text_drag
            .is_some_and(|drag| drag.pointer_id != sample.id)
        {
            // 非拖选归属指针移动仍路由给 runtime（保持多指手势），但不覆盖宿主当前主指针悬停与按键瞬态。
            let input = pointer_input(window, &sample, point);
            let report = self.runtime.dispatch_pointer(input);
            self.surface_turn_report(Some(window.ctx.key()), &report);
            ignore_expected_dispatch(report)?;
            return Ok(());
        }
        window.hover_convergence.unlock_if_point_differs(point);
        window.pointer = Some(point);
        window.pointer_buttons = sample.buttons;
        if window.scrollbar_drag.is_some() {
            if window.scene.as_ref().is_some_and(|scene| {
                let vp = scene.viewport();
                point.x >= 0.0 && point.y >= 0.0 && point.x < vp.width() && point.y < vp.height()
            }) {
                self.arm_leave_tracking(window);
            }
            self.refresh_cursor(window);
            return self.drag_scrollbar(window, point);
        }
        self.arm_leave_tracking(window);
        // 鼠标未按住主键却收到移动（例如漏收抬起或失焦残留）时立即结束旧文本拖选，防止无键悬停扩选。
        if window
            .text_drag
            .is_some_and(|drag| drag.pointer_id == sample.id)
            && sample.pointer_type == PointerType::Mouse
            && !sample.buttons.primary()
        {
            window.text_drag = None;
        }
        // 拖选的 caret 必须来自最新已提交场景：按下/上一次移动可能已推进
        // 编辑器位置，而窗口尚未重绘。
        if window.text_drag.is_some_and(|drag| {
            drag.pointer_id == sample.id
                && (sample.buttons.primary()
                    || (sample.pointer_type != PointerType::Mouse && sample.pressure > 0.0))
        }) {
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
            let kb_pressed = self.runtime.keyboard_pressed_node(Some(window.ctx));
            let sig = window_non_pointer_env_sig(
                window,
                snapshot,
                self.direction,
                self.system_preferences,
                kb_pressed,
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
        if window.scrollbar_drag.is_some() || window.text_drag.is_some() {
            // 拖动滚动条或拖选文本期间指针归宿主捕获，移出客户区不得向内容派发 leave 或清空按键/拖动状态。
            window.tracking_leave = false;
            return Ok(());
        }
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
        if window.scrollbar_drag.is_some() {
            return Ok(());
        }
        let sample = mouse_sample(PointerEventKind::Up, button, lparam, false);
        self.pointer_up(window, sample)
    }

    fn pointer_up(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
    ) -> Result<(), HostError> {
        if window
            .scrollbar_drag
            .is_some_and(|drag| drag.pointer_id != sample.id)
        {
            return Ok(());
        }
        let point = logical_point(window, sample.physical);
        let owns = owns_pointer_transient(window, &sample);
        if window.scrollbar_drag.is_some() || owns {
            window.hover_convergence.unlock_if_point_differs(point);
            window.pointer = Some(point);
            window.pointer_buttons = sample.buttons;
        }
        if window.scrollbar_drag.is_some() {
            // 松开只结束拖动：不激活指针下的元素，也不改焦点。
            if sample.kind == PointerEventKind::Up {
                self.end_scrollbar_drag(window);
            } else {
                self.abort_scrollbar_drag(window);
                window.pointer_buttons = PointerButtons::NONE;
                window.release_capture = true;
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
        if owns {
            // 捕获释放在窗口过程借出宿主之后进行：`ReleaseCapture` 会同步送达
            // `WM_CAPTURECHANGED`，嵌套的 `with_host` 不能与外层 `&mut Host` 重叠。
            window.release_capture = true;
            window.pressed = None;
            if window
                .text_drag
                .is_some_and(|drag| drag.pointer_id == sample.id)
            {
                window.text_drag = None;
            }
            window.paint_requested = true;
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
            self.refresh_cursor(window);
        }
        self.forward_long_press_menu(window);
        Ok(())
    }

    /// 指针交互取消：路由 pointercancel；仅归属指针释放捕获并清除宿主按压/拖选瞬态。
    fn pointer_cancelled(
        &mut self,
        window: &mut WindowHost,
        sample: PointerSample,
    ) -> Result<(), HostError> {
        let owns = owns_pointer_transient(window, &sample);
        let position = if owns {
            window.pointer.unwrap_or(Point::ZERO)
        } else {
            logical_point(window, sample.physical)
        };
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
        if owns {
            window.pressed = None;
            if window
                .text_drag
                .is_some_and(|drag| drag.pointer_id == sample.id)
            {
                window.text_drag = None;
            }
            window.pointer_buttons = PointerButtons::NONE;
            window.release_capture = true;
            window.paint_requested = true;
            self.refresh_cursor(window);
        }
        self.forward_long_press_menu(window);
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
        const POINTER_MSG_FLAG_CANCELED: usize = 0x8000 << 16;
        let pointer_id = (wparam.0 & 0xFFFF) as u32;
        let canceled_wparam = (wparam.0 & POINTER_MSG_FLAG_CANCELED) != 0;
        let kind = match message {
            WM_POINTERDOWN => PointerEventKind::Down,
            WM_POINTERUPDATE => PointerEventKind::Move,
            WM_POINTERUP => PointerEventKind::Up,
            WM_POINTERENTER => PointerEventKind::Enter,
            WM_POINTERLEAVE => PointerEventKind::Leave,
            _ => return Ok(()),
        };
        if kind == PointerEventKind::Leave {
            let other_owner = window
                .scrollbar_drag
                .is_some_and(|drag| drag.pointer_id != pointer_id)
                || window
                    .text_drag
                    .is_some_and(|drag| drag.pointer_id != pointer_id)
                || (window.pressed.is_some() && window.pointer_id != pointer_id);
            if canceled_wparam {
                if window
                    .scrollbar_drag
                    .is_some_and(|drag| drag.pointer_id == pointer_id)
                {
                    self.abort_scrollbar_drag(window);
                    window.release_capture = true;
                    window.tracking_leave = false;
                    window.pointer = None;
                    window.pointer_buttons = PointerButtons::NONE;
                    window.hover_convergence.reset();
                    window.hovered = None;
                    window.paint_requested = true;
                    self.refresh_cursor(window);
                    return Ok(());
                }
                if window
                    .text_drag
                    .is_some_and(|drag| drag.pointer_id == pointer_id)
                {
                    let sample = PointerSample {
                        kind: PointerEventKind::Cancel,
                        id: pointer_id,
                        pointer_type: window.pointer_type,
                        primary: true,
                        physical: (0, 0),
                        button: None,
                        buttons: PointerButtons::NONE,
                        pressure: 0.0,
                    };
                    self.pointer_cancelled(window, sample)?;
                    window.tracking_leave = false;
                    window.pointer = None;
                    window.hover_convergence.reset();
                    window.hovered = None;
                    self.refresh_cursor(window);
                    return Ok(());
                }
                if other_owner {
                    let sample = PointerSample {
                        kind: PointerEventKind::Cancel,
                        id: pointer_id,
                        pointer_type: PointerType::Touch,
                        primary: false,
                        physical: (0, 0),
                        button: None,
                        buttons: PointerButtons::NONE,
                        pressure: 0.0,
                    };
                    return self.pointer_cancelled(window, sample);
                }
            }
            if other_owner {
                return Ok(());
            }
            return self.pointer_left(window);
        }
        // WM_POINTERENTER 与随后的 update 一样只更新命中路径；携带 `POINTER_MESSAGE_FLAG_CANCELED` 的
        // update/up 归一化为 Cancel。
        let kind =
            if canceled_wparam && matches!(kind, PointerEventKind::Move | PointerEventKind::Up) {
                PointerEventKind::Cancel
            } else if kind == PointerEventKind::Enter {
                PointerEventKind::Move
            } else {
                kind
            };
        let Some(sample) = self.os_pointer_sample(window, pointer_id, kind) else {
            // 指针在消息派发前已经结束；这是一次正常竞态。
            return Ok(());
        };
        // `EnableMouseInPointer(true)` 下按住右键/中键时松开左键只发 `WM_POINTERUPDATE`（不发 `WM_POINTERUP`）：
        // 主键已抬起时立即同步场景并结束鼠标滚动条/文本拖动，防止后续最后键抬起或悬停造成拖动滞留。
        if message == WM_POINTERUPDATE
            && sample.kind == PointerEventKind::Move
            && sample.pointer_type == PointerType::Mouse
            && !sample.buttons.primary()
        {
            if window
                .scrollbar_drag
                .is_some_and(|drag| drag.pointer_id == sample.id)
            {
                self.refresh_input_scene(window)?;
                let release = PointerSample {
                    kind: PointerEventKind::Up,
                    ..sample
                };
                return self.pointer_up(window, release);
            }
            if window
                .text_drag
                .is_some_and(|drag| drag.pointer_id == sample.id)
            {
                window.text_drag = None;
            }
        }
        let secondary_up = window.scrollbar_drag.is_none()
            && sample.kind == PointerEventKind::Up
            && sample.button == Some(MouseButton::Secondary);
        let screen = secondary_up.then(|| client_to_screen(window.hwnd(), sample.physical));
        let result = match sample.kind {
            PointerEventKind::Down => {
                let focus = sample.primary
                    && !matches!(
                        sample.button,
                        Some(MouseButton::Secondary | MouseButton::Middle | MouseButton::Other)
                    );
                self.pointer_down(window, sample, focus)
            }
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
            POINTER_CHANGE_FOURTHBUTTON_DOWN
            | POINTER_CHANGE_FOURTHBUTTON_UP
            | POINTER_CHANGE_FIFTHBUTTON_DOWN
            | POINTER_CHANGE_FIFTHBUTTON_UP => Some(MouseButton::Other),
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
            .map(|sample| logical_point(window, sample.physical))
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

    /// `WM_POINTERCAPTURECHANGED`：仅当丢失捕获的指针属于当前拖动/按压或不存在活动交互时才释放捕获。
    pub(super) fn pointer_capture_lost(
        &mut self,
        window: &mut WindowHost,
        pointer_id: u32,
    ) -> Result<(), HostError> {
        if window
            .scrollbar_drag
            .is_some_and(|drag| drag.pointer_id != pointer_id)
            || window
                .text_drag
                .is_some_and(|drag| drag.pointer_id != pointer_id)
            || (window.pressed.is_some() && window.pointer_id != pointer_id)
        {
            return Ok(());
        }
        self.capture_lost(window)
    }

    /// 捕获丢失（例如系统抢走指针）：结束按压、文本拖选与 thumb 拖动，释放 runtime 捕获。
    pub(super) fn capture_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let drag = self.abort_scrollbar_drag(window);
        let pressed = window.pressed.take().is_some();
        let text_drag = window.text_drag.take();
        let had_keyboard_press = self
            .runtime
            .keyboard_pressed_node(Some(window.ctx))
            .is_some();
        window.pointer_buttons = PointerButtons::NONE;
        if pressed || text_drag.is_some() {
            let sample = PointerSample {
                kind: PointerEventKind::Cancel,
                id: text_drag.map_or(window.pointer_id, |drag| drag.pointer_id),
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
        if pressed || text_drag.is_some() || drag || had_keyboard_press {
            window.paint_requested = true;
        }
        self.refresh_cursor(window);
        if window.in_size_move {
            self.leave_size_move_window(window)?;
        }
        Ok(())
    }

    /// 窗口获得原生焦点（`WM_SETFOCUS`）：恢复激活态、立即可见光标并重新对齐闪烁相位。
    pub(super) fn focus_gained(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let was_focused = std::mem::replace(&mut window.window_focused, true);
        if !was_focused {
            window.paint_requested = true;
            bump_env_generation(window);
        }
        self.reset_caret_blink(window);
        Ok(())
    }

    /// 焦点丢失：隐藏光标与闪烁定时器、柔化选区、清除按住瞬态、文本拖选、thumb 拖动与组合。
    pub(super) fn focus_lost(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        window.char_suppression = None;
        crate::host::window::caret::deactivate_window_focus_state(window);
        // 失焦后 Alt 的按下状态不再可信；助记符不能停在显示状态。
        if window.access_keys_visible {
            window.access_keys_visible = false;
            window.paint_requested = true;
            bump_env_generation(window);
        }
        let was_dragging = self.abort_scrollbar_drag(window);
        let was_pressed = window.pressed.take().is_some();
        let was_text_drag = window.text_drag.take().is_some();
        let was_keyboard_pressed = self
            .runtime
            .keyboard_pressed_node(Some(window.ctx))
            .is_some();
        if was_pressed || was_text_drag || was_dragging {
            window.release_capture = true;
        }
        let _ = self.runtime.release_pointer_capture_of(window.ctx);
        window.pointer_buttons = PointerButtons::NONE;
        let cancel_result = self.cancel_compositions(window);
        let cancelled = cancel_result.as_ref().copied().unwrap_or(false);
        if cancelled || was_pressed || was_text_drag || was_dragging || was_keyboard_pressed {
            window.paint_requested = true;
        }
        self.refresh_cursor(window);
        if window.in_size_move {
            self.leave_size_move_window(window)?;
        }
        cancel_result.map(|_| ())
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
        let fresh_cached = window.last_snapshot.as_ref().filter(|_| {
            self.runtime
                .presentation_revision_of(window.ctx)
                .is_ok_and(|rev| rev == window.snapshot_revision)
        });
        let owned;
        let snapshot = match fresh_cached {
            Some(cached) => cached,
            None => {
                let Ok(built) = self.runtime.presentation_of(window.ctx) else {
                    return false;
                };
                owned = built;
                &owned
            }
        };
        let composing = any_composition(snapshot);
        if !composing && focused_input(snapshot).is_none() {
            return false;
        }
        // 安全：GetKeyState 只查询本线程最近一条键盘消息的修饰键状态。
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL.0)) } < 0;
        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        accelerator_is_shadowed(
            VIRTUAL_KEY(message.wParam.0 as u16),
            control,
            shift,
            composing,
        )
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

    /// 用已构建的场景重新命中最后的指针位置；只刷新 hover。
    ///
    /// 场景构建前与输入派发前调用。按压目标是 capture-based 的，不在这里
    /// 重新评估；目标失效由构建后的 [`Host::revalidate_pointer`] 清除。
    pub(super) fn rehit_hover(&self, window: &mut WindowHost) -> bool {
        if window.scrollbar_drag.is_some() {
            return window.hovered.take().is_some();
        }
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
        let mut to_clear: Vec<&'static str> = Vec::new();
        let mut to_register: Vec<(&'static str, HWND)> = Vec::new();
        for (&key, window) in &self.windows {
            let should = should_register(
                self.show_windows,
                self.runtime.window_visible(window.ctx),
                self.runtime.window_has_drop_handler(window.ctx),
            );
            if !should {
                if window.drop_target.is_some() || window.drag_over.is_some() {
                    to_clear.push(key);
                }
            } else if window.drop_target.is_none() {
                to_register.push((key, window.hwnd()));
            }
        }
        for key in to_clear {
            if let Some(window) = self.windows.get_mut(key) {
                window.drop_target = None;
                clear_drag_hover(window);
            }
        }
        for (key, hwnd) in to_register {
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

/// 经已提交场景的 `parent()` 链按 O(depth) 构造从目标到根的路径；
/// 若链条停在被提升的 `<overlay>` 根（非快照顶层根），再从快照补全其 DOM 祖先链，
/// 确保覆盖层内部节点的 `:hover`/`:active`/`:focus-within` 与完整快照遍历 100% 一致。
fn fast_node_path(
    scene: Option<&Scene>,
    snapshot: &PresentationSnapshot,
    target: Option<NodeId>,
) -> Vec<NodeId> {
    let Some(target) = target else {
        return Vec::new();
    };
    if let Some(scene) = scene
        && scene.cache_key().snapshot_revision() == snapshot.revision()
        && scene.node(target).is_some()
    {
        let mut path = Vec::with_capacity(8);
        let mut cursor = Some(target);
        while let Some(id) = cursor {
            path.push(id);
            cursor = scene.node(id).and_then(zenui_render::SceneElement::parent);
        }
        if let Some(&top) = path.last()
            && !snapshot.roots().iter().any(|root| root.id() == Some(top))
        {
            let tail = node_path(snapshot, Some(top));
            if tail.len() > 1 {
                path.extend_from_slice(&tail[1..]);
            }
        }
        return path;
    }
    node_path(snapshot, Some(target))
}

/// 用当前快照与宿主瞬态刷新交互路径；输入未变时 O(1) 零分配直接返回，路径内容变化时推进 generation。
pub(super) fn refresh_interaction_paths(
    snapshot: &PresentationSnapshot,
    window: &mut WindowHost,
    keyboard_pressed: Option<NodeId>,
) {
    let pressed = window.pressed.or(keyboard_pressed);
    let focus = snapshot.focus();
    let key = InteractionKey {
        revision: snapshot.revision(),
        hovered: window.hovered,
        pressed,
        focus,
    };
    if window.last_interaction_key == Some(key) {
        return;
    }
    let scene = window.scene.as_ref();
    let hover = fast_node_path(scene, snapshot, window.hovered);
    let press = fast_node_path(scene, snapshot, pressed);
    let focus_path = fast_node_path(scene, snapshot, focus);
    window.last_interaction_key = Some(key);
    if window.interaction.hover_path() == hover.as_slice()
        && window.interaction.press_path() == press.as_slice()
        && window.interaction.focus_path() == focus_path.as_slice()
    {
        return;
    }
    let generation = window.interaction.generation().wrapping_add(1);
    window.interaction = InteractionPaths::new(hover, press, focus_path, generation);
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

/// 物理客户区坐标按当前已提交场景 scale 换算成逻辑坐标。
fn logical_point(window: &WindowHost, physical: (i32, i32)) -> Point {
    let scale = window
        .scene
        .as_ref()
        .map_or(1.0, |scene| scene.viewport().scale());
    Point::new(physical.0 as f32 / scale, physical.1 as f32 / scale)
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

/// 当前样本是否拥有窗口的按压/文本拖选/捕获瞬态；并发非归属指针返回 `false`，避免越权释放捕获或打断活动拖选。
fn owns_pointer_transient(window: &WindowHost, sample: &PointerSample) -> bool {
    if window
        .scrollbar_drag
        .is_some_and(|drag| drag.pointer_id != sample.id)
        || window
            .text_drag
            .is_some_and(|drag| drag.pointer_id != sample.id)
    {
        return false;
    }
    window.pointer_id == sample.id || (sample.primary && window.pressed.is_none())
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

/// `WM_MOUSEMOVE` 的样本：按键位直接取自 `wParam`（`MK_LBUTTON`/`MK_RBUTTON`/`MK_MBUTTON`），
/// 与消息产生时刻精确一致且在隐藏测试中确定性可测。
fn mouse_move_sample(wparam: WPARAM, lparam: LPARAM) -> PointerSample {
    const MK_LBUTTON: usize = 0x0001;
    const MK_RBUTTON: usize = 0x0002;
    const MK_MBUTTON: usize = 0x0010;
    let buttons = PointerButtons::new(
        (wparam.0 & MK_LBUTTON) != 0,
        (wparam.0 & MK_RBUTTON) != 0,
        (wparam.0 & MK_MBUTTON) != 0,
    );
    PointerSample {
        kind: PointerEventKind::Move,
        id: 1,
        pointer_type: PointerType::Mouse,
        primary: true,
        physical: lparam_point(lparam),
        button: Some(MouseButton::Primary),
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
    let active_drag = sample.kind == PointerEventKind::Move
        && (sample.buttons.primary()
            || (sample.pointer_type != PointerType::Mouse && sample.pressure > 0.0));
    let (caret, drag_word, drag_line) = if active_drag
        && let Some(drag) = window.text_drag.filter(|drag| drag.pointer_id == sample.id)
        && let Some(scene) = window.scene.as_ref()
        && let Some(element) = scene.node(drag.node)
    {
        let user_select = element.user_select();
        let caret = element.caret_index(point);
        let (word, line) = if matches!(user_select, UserSelectVal::None | UserSelectVal::All) {
            (None, None)
        } else {
            (
                scene.word_range_at_point(drag.node, point),
                scene.paragraph_range_at_point(drag.node, point),
            )
        };
        (caret, word, line)
    } else {
        (None, None, None)
    };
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
    .with_drag_word(drag_word)
    .with_drag_line(drag_line)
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
