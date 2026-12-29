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

    /// 窗口 DPI 变更时同步刷新双击距离容差（防止高 DPI 屏幕容差过小打断双击/三击）。
    pub(super) fn refresh_double_click_settings_for_hwnd(&mut self, hwnd: HWND) {
        if self.show_windows {
            self.runtime
                .set_pointer_settings(system_double_click_settings(hwnd));
        }
    }

    /// 按当前快照聚焦输入状态动态启停系统光标闪烁定时器；
    /// 无聚焦可编辑输入、只读、非空选区、组合中、窗口后台或系统禁用闪烁时保持零定时唤醒。
    pub(in crate::host) fn sync_caret_blink_timer(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
    ) {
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
    }

    /// 闪烁 caret；只有聚焦可编辑折叠输入、非组合且窗口在前台时才翻转，后台窗口隐藏光标。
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
        let visible = blinked(window.caret_visible, blinkable, composing, foreground);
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
