//! 窗口级文本光标闪烁生命周期、系统双击容差同步与定时器常量。
//!
//! 负责按当前焦点、只读/选区/组合状态与系统闪烁设置动态启停 `CARET_BLINK_TIMER`，
//! 保证无聚焦、只读、非空选区、窗口后台或系统禁用闪烁（`INFINITE`）时保持 0 Hz 零定时唤醒。

use super::*;

/// caret 闪烁定时器；OS 原生编辑控件的缺省周期约为 530ms。
const CARET_BLINK_TIMER: usize = 1;
pub(in crate::host) const CARET_BLINK_MS: u32 = 530;
/// runtime 唯一截止定时器；行为来源、延迟任务与长按共用一个。
pub(in crate::host) const DEADLINE_TIMER: usize = 2;
/// 动画帧定时器；场景报告 `frame_delay` 时按该间隔重绘。
pub(in crate::host) const MOTION_TIMER: usize = 3;

/// 统一切换窗口到失焦非激活态：清 `window_focused`、置不可见光标、停用闪烁定时器，
/// 并在状态变化时推进环境代际与标脏，消除多处手写副本。
pub(in crate::host) fn deactivate_window_focus_state(window: &mut WindowHost) {
    let was_focused = std::mem::replace(&mut window.window_focused, false);
    if was_focused {
        window.paint_requested = true;
        crate::host::preferences::bump_env_generation(window);
    }
    if window.caret_visible {
        window.caret_visible = false;
        window.paint_requested = true;
    }
    if let Some(timer) = window.blink_timer.take() {
        // 安全：定时器属于本窗口；重复销毁安全。
        unsafe {
            let _ = KillTimer(Some(window.hwnd()), timer);
        }
    }
}

impl Host {
    /// 立刻令光标可见并重设系统闪烁定时器相位（连续打字或导航期间保持稳定常亮）。
    pub(in crate::host) fn reset_caret_blink(&self, window: &mut WindowHost) {
        if !window.caret_visible {
            window.caret_visible = true;
            window.paint_requested = true;
        }
        if let (Some(timer), Some(ms)) = (window.blink_timer, self.caret_blink_ms) {
            // 安全：对已存在定时器 ID 调用 `SetTimer` 原地重置到期时间，不产生新定时器。
            unsafe {
                let _ = SetTimer(Some(window.hwnd()), timer, ms, None);
            }
        }
    }

    /// 窗口 DPI 变更时同步刷新双击距离容差与系统光标宽度/闪烁设置（防止高 DPI 容差塌陷或跨屏光标宽度陈旧）。
    pub(super) fn refresh_dpi_and_caret_settings_for_hwnd(&mut self, hwnd: HWND) {
        if !self.show_windows {
            return;
        }
        self.runtime
            .set_pointer_settings(system_double_click_settings(hwnd));
        let next_blink = system_caret_blink_ms();
        let next_width = system_caret_width_px();
        if self.caret_blink_ms != next_blink || self.caret_width_px != next_width {
            self.caret_blink_ms = next_blink;
            self.caret_width_px = next_width;
            for window in self.windows.values_mut() {
                if let Some(timer) = window.blink_timer.take() {
                    // 安全：定时器属于本窗口；重设周期前先撤销旧定时器。
                    unsafe {
                        let _ = KillTimer(Some(window.hwnd()), timer);
                    }
                }
                window.caret_visible = window.window_focused;
                crate::host::preferences::note_preference_change(window);
                crate::host::gpu::request_repaint(window);
            }
        }
    }

    /// 隐藏宿主（`!self.show_windows`）在窗口恢复显示/启用或前焦点窗口关闭后，
    /// 按运行时焦点同步恢复该窗口的逻辑激活态与光标可见性。
    pub(in crate::host) fn restore_hidden_window_focus(&mut self, key: &'static str) {
        if self.show_windows {
            return;
        }
        let runtime_focused = self.runtime.focused_window().map(|w| w.key()) == Some(key);
        let Some(window) = self.windows.get_mut(key) else {
            return;
        };
        if !runtime_focused
            || !window.enabled
            || window.close_requested
            || !self.runtime.window_visible(window.ctx)
        {
            return;
        }
        if !window.window_focused {
            window.window_focused = true;
            window.caret_visible = true;
            window.paint_requested = true;
            crate::host::preferences::bump_env_generation(window);
        }
    }

    /// 清除窗口焦点瞬态（隐藏光标、停用闪烁定时器、清除按压、文本拖选与助记符），不要求窗口在 runtime 内可见。
    pub(in crate::host) fn clear_window_focus_without_runtime(&self, window: &mut WindowHost) {
        window.char_suppression = None;
        deactivate_window_focus_state(window);
        if window.access_keys_visible {
            window.access_keys_visible = false;
            window.paint_requested = true;
            crate::host::preferences::bump_env_generation(window);
        }
        let was_active = window.active_pointer.take().is_some();
        let was_scrollbar = window.scrollbar_drag.take().is_some();
        let was_pressed = window.pressed.take().is_some();
        let was_text_drag = window.text_drag.take().is_some();
        if was_active || was_scrollbar || was_pressed || was_text_drag {
            window.release_capture = true;
            window.paint_requested = true;
        }
        window.pointer_buttons = zenui_runtime::PointerButtons::NONE;
    }

    /// 在 `without_routing` / `RoutingSuppressGuard` 调用 `ShowWindow`、`EnableWindow`、
    /// `SetForegroundWindow` 或 `DestroyWindow` 后，按真实原生前台窗口对账所有已打开窗口的
    /// `window_focused` 状态，防止被抑制的 `WM_SETFOCUS` / `WM_KILLFOCUS` 留下僵死光标或错误选区态。
    pub(in crate::host) fn sync_native_window_focus(&mut self) -> Result<(), HostError> {
        if !self.show_windows {
            return Ok(());
        }
        // 安全：只读取前台窗口句柄用于比较。
        let fg = unsafe { GetForegroundWindow() };
        let transitions: Vec<(&'static str, bool)> = self
            .windows
            .iter()
            .filter_map(|(&key, window)| {
                let active = window.native.shown
                    && window.enabled
                    && !window.close_requested
                    && window.hwnd() == fg;
                (window.window_focused != active).then_some((key, active))
            })
            .collect();
        let mut first_error = None;
        for (key, active) in transitions {
            if active {
                if let Err(err) = self.with_window(key, |host, window| host.focus_gained(window)) {
                    first_error.get_or_insert(err);
                }
            } else {
                let visible = self
                    .windows
                    .get(key)
                    .is_some_and(|w| !w.close_requested && self.runtime.window_visible(w.ctx));
                if visible {
                    if let Err(err) = self.with_window(key, |host, window| host.focus_lost(window))
                    {
                        first_error.get_or_insert(err);
                    }
                } else if let Some(mut window) = self.windows.remove(key) {
                    self.clear_window_focus_without_runtime(&mut window);
                    self.windows.insert(key, window);
                }
                // `sync_native_window_focus` 运行在 `wndproc` 之外；立即排空该窗口的延迟释放捕获标志，
                // 避免句柄保留僵尸捕获或在后续消息中误释另一窗口的活动捕获。
                let release_hwnd = self.windows.get_mut(key).and_then(|window| {
                    std::mem::take(&mut window.release_capture).then(|| window.hwnd())
                });
                if let Some(hwnd) = release_hwnd {
                    // 安全：仅当本窗口仍持有线程捕获时释放，且在禁止重入区间避免同步 `WM_CAPTURECHANGED` 重入。
                    self.without_routing(None, |_| unsafe {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                    });
                }
            }
        }
        match first_error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// 把原生前台窗口对齐到运行时焦点，仅在本应用已处于前台时执行；
    /// 实际激活/失焦与瞬态清理统一交由 [`Self::sync_native_window_focus`] 按 OS 真值对账。
    pub(in crate::host) fn focus_native_focused_window(&mut self) -> Result<(), HostError> {
        if !self.show_windows {
            if let Some(key) = self.runtime.focused_window().map(|window| window.key()) {
                self.restore_hidden_window_focus(key);
            }
            return Ok(());
        }
        // 安全：只读取前台窗口句柄用于比较。
        let previous = unsafe { GetForegroundWindow() };
        if self.key_for(previous).is_none() {
            return Ok(());
        }
        if let Some(key) = self.runtime.focused_window().map(|window| window.key())
            && let Some(window) = self.windows.get(key)
            && window.native.shown
            && !window.close_requested
            && window.enabled
        {
            let hwnd = window.hwnd();
            self.without_routing(None, |_| unsafe {
                let _ = SetForegroundWindow(hwnd);
            });
        }
        self.sync_native_window_focus()
    }

    /// 按当前快照聚焦输入状态动态启停系统光标闪烁定时器；
    /// 无聚焦可编辑输入、只读、非空选区、组合中、窗口后台或系统禁用闪烁时保持零定时唤醒。
    ///
    /// 返回本次同步是否将 `window.caret_visible` 由 `false` 翻转为 `true`。
    pub(in crate::host) fn sync_caret_blink_timer(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
    ) -> bool {
        let was_visible = window.caret_visible;
        let blink_node = (!window.close_requested
            && window.enabled
            && window.window_focused
            && self.runtime.window_visible(window.ctx))
        .then(|| focused_caret_blinkable(snapshot))
        .flatten();
        let node_changed = window.last_blink_node != blink_node;
        window.last_blink_node = blink_node;

        if let Some(_node) = blink_node {
            if let Some(blink_ms) = self.caret_blink_ms {
                if window.blink_timer.is_none() || node_changed {
                    window.caret_visible = true;
                    // 安全：HWND 在窗口条目析构前有效；同 ID 调用 `SetTimer` 原地重置相位。
                    let timer =
                        unsafe { SetTimer(Some(window.hwnd()), CARET_BLINK_TIMER, blink_ms, None) };
                    window.blink_timer = (timer != 0).then_some(timer);
                }
            } else {
                // 系统设置禁用了光标闪烁（`GetCaretBlinkTime() == INFINITE`）：常亮且不启定时器。
                window.caret_visible = true;
                if let Some(timer) = window.blink_timer.take() {
                    // 安全：定时器属于本窗口；重复销毁安全。
                    unsafe {
                        let _ = KillTimer(Some(window.hwnd()), timer);
                    }
                }
            }
        } else if let Some(timer) = window.blink_timer.take() {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(window.hwnd()), timer);
            }
        }
        !was_visible && window.caret_visible
    }

    /// 闪烁 caret；只有聚焦可编辑折叠输入、非组合且窗口在前台时才翻转，后台窗口隐藏光标；
    /// 系统禁用闪烁（`caret_blink_ms == None`）时在可编辑聚焦前景态保持常亮。
    pub(in crate::host) fn blink_caret(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<(), HostError> {
        let (blinkable, composing) = self.with_presentation(window, |snapshot| {
            (
                focused_caret_blinkable(snapshot).is_some(),
                focused_composition(snapshot),
            )
        })?;
        // 隐藏窗口无法成为前台窗口；测试可以注入前台状态覆盖真实查询，但同样受 `window_focused` 约束。
        #[cfg(test)]
        let foreground = window.window_focused
            && window
                .foreground
                .unwrap_or_else(|| unsafe { GetForegroundWindow() } == window.hwnd());
        // 安全：只读取前台窗口句柄用于比较。
        #[cfg(not(test))]
        let foreground = window.window_focused && unsafe { GetForegroundWindow() } == window.hwnd();
        let visible = if self.caret_blink_ms.is_none() {
            blinkable && !composing && foreground
        } else {
            blinked(window.caret_visible, blinkable, composing, foreground)
        };
        if visible == window.caret_visible {
            return Ok(());
        }
        window.caret_visible = visible;
        window.paint_requested = true;
        Ok(())
    }
}

/// 一次闪烁后的 caret 可见性：只有聚焦可编辑折叠输入、非组合且窗口在前台时才翻转；
/// 无聚焦、组合中或后台窗口一律隐藏（`false`），避免光标在后台僵死常亮。
pub(in crate::host) const fn blinked(
    current: bool,
    focused: bool,
    composing: bool,
    foreground: bool,
) -> bool {
    if focused && !composing && foreground {
        !current
    } else {
        false
    }
}
