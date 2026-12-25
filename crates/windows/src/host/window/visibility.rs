//! 原生窗口可见性同步与零白屏隐藏态预渲染协议。
//!
//! 负责将运行时窗口可见状态同步至 Win32 `ShowWindow`，并在可见宿主首次揭幕前
//! 于隐藏态完成首帧渲染、交换链提交与有界 GPU 围栏等待，避免首次 `ShowWindow`
//! 闪出未合成白帧或阻塞消息循环触发 DWM 幽灵窗口。

use super::*;

impl Host {
    /// 先隐藏所有不再可见的原生窗口，再为待显示窗口预渲染首帧。
    pub(super) fn sync_hidden_visibility(&mut self) {
        let mut to_hide: Vec<&'static str> = Vec::new();
        for (&key, window) in &self.windows {
            let show = self.show_windows && self.runtime.window_visible(window.ctx);
            if window.native.shown && !show {
                to_hide.push(key);
            }
        }
        for key in to_hide {
            self.set_native_visible(key, false, false);
        }
    }

    /// 零白屏首帧协议：在 `ShowWindow(SW_SHOW)` 之前于隐藏态为待显示窗口完成首帧构建、
    /// 交换链呈现与 DirectComposition 提交；仅在可见宿主（`show_windows == true`）启用，
    /// 隐藏模式与无头测试路径保持零变更。
    pub(super) fn pre_render_pending_shows(&mut self) -> Result<(), HostError> {
        if !self.show_windows {
            return Ok(());
        }
        let mut pending: Vec<&'static str> = Vec::new();
        for (&key, window) in &self.windows {
            if !window.close_requested
                && !window.native.shown
                && self.runtime.window_visible(window.ctx)
            {
                pending.push(key);
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        self.drain_scroll_requests();
        let mut any_presented = false;
        for key in &pending {
            self.render_key(key)?;
            if let Some(window) = self.windows.get_mut(key) {
                let ready = !window.surface_needs_present && window.last_presented_geom.is_some();
                window.pre_rendered_for_show = ready;
                any_presented |= ready;
            }
        }
        // 硬件 DX12 下等待极短有界围栏（首帧通常 < 1ms），确保首帧翻转包已落入 DWM 合成再揭幕。
        if any_presented
            && !self.adapter_is_warp
            && let Some(fence) = self.resize_fence.as_mut()
        {
            fence.signal_and_wait(&self.queue, 8);
        }
        Ok(())
    }

    /// 运行时可见性与 native `ShowWindow` 状态对齐；隐藏模式从不显示窗口。
    ///
    /// 稳态无变化时直接原位检查，零堆分配。
    pub(in crate::host) fn sync_visibility(&mut self) {
        let mut updates: Vec<(&'static str, bool)> = Vec::new();
        for (&key, window) in &self.windows {
            let show = self.show_windows && self.runtime.window_visible(window.ctx);
            if window.native.shown != show {
                updates.push((key, show));
            }
        }
        if updates.is_empty() {
            return;
        }
        let focused_key = self.runtime.focused_window().map(|w| w.key());
        let showing_count = updates.iter().filter(|(_, show)| *show).count();
        let mut clean_pre_rendered: Vec<&'static str> = Vec::new();
        for (key, show) in updates {
            let activate = !show || showing_count <= 1 || focused_key == Some(key);
            if self.set_native_visible_inner(key, show, activate, false) {
                clean_pre_rendered.push(key);
            }
        }
        // 路由关闭期间其它已可见窗口可能收到并跳过了重绘消息；保留本批全部干净预渲染窗口的
        // 状态，避免多窗口同批首次显示时互相标脏，仅标脏其余窗口。
        for (&other_key, other) in &mut self.windows {
            if clean_pre_rendered.contains(&other_key) {
                continue;
            }
            other.paint_requested = true;
        }
    }

    /// 每个原生窗口应有的可见性；隐藏的运行时窗口与 CI 隐藏模式都是 false。
    #[cfg(test)]
    pub(in crate::host) fn desired_visibility(&self) -> Vec<(&'static str, bool)> {
        self.windows
            .iter()
            .map(|(&key, window)| {
                (
                    key,
                    self.show_windows && self.runtime.window_visible(window.ctx),
                )
            })
            .collect()
    }

    /// 切换一个窗口的原生可见性；刷新期间清空 USERDATA，避免 ShowWindow
    /// 同步派发的焦点/尺寸消息重入正被借出的宿主。
    pub(in crate::host) fn set_native_visible(
        &mut self,
        key: &'static str,
        show: bool,
        activate: bool,
    ) {
        self.set_native_visible_inner(key, show, activate, true);
    }

    /// 切换原生可见性的内部实现；返回该窗口是否以完全干净的隐藏态预渲染首帧完成揭幕。
    fn set_native_visible_inner(
        &mut self,
        key: &'static str,
        show: bool,
        activate: bool,
        mark_others_dirty: bool,
    ) -> bool {
        let Some(window) = self.windows.get_mut(key) else {
            return false;
        };
        if window.native.shown == show {
            return false;
        }
        if !show {
            // 隐藏窗口不保留光标语义；实际系统光标由下一次进入其它窗口的
            // `WM_SETCURSOR` 接管，这里只清除宿主缓存。
            window.cursor = Cursor::Default;
        }
        let hwnd = window.hwnd();
        let cmd = if !show {
            SW_HIDE
        } else if activate {
            SW_SHOW
        } else {
            SW_SHOWNA
        };
        // ShowWindow 会同步派发激活/焦点消息给同进程的其它窗口；整个调用期间
        // 清除所有窗口过程的宿主地址，避免重入正在借出的 Host。
        self.without_routing(None, |_| {
            // 安全：HWND 由窗口条目持有。
            unsafe {
                let _ = ShowWindow(hwnd, cmd);
                if !show && GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
            }
        });
        let Some(window) = self.windows.get_mut(key) else {
            return false;
        };
        window.native.shown = show;
        let was_pre_rendered = std::mem::take(&mut window.pre_rendered_for_show);
        window.wheel.reset();
        // 隐藏保留焦点与偏移；显示按 ADR 不触发显露，因此丢弃待处理请求。
        window.reveal_requested = false;
        window.reveal_node = None;
        let mut preserved_surface = false;
        let mut clean_pre_render = false;
        if show && was_pre_rendered {
            let cur_size = client_size(hwnd).ok();
            // 安全：HWND 由窗口条目持有，仅读取当前窗口 DPI。
            let cur_dpi = unsafe { GetDpiForWindow(hwnd) };
            let geom_matches = !window.surface_needs_present
                && window
                    .last_presented_geom
                    .is_some_and(|(pw, ph, pdpi, _, _, _)| {
                        cur_size == Some((pw, ph)) && pdpi == cur_dpi
                    });
            if geom_matches {
                preserved_surface = true;
                if !window.paint_requested {
                    clean_pre_render = true;
                    window.paint_region = false;
                    // 安全：首帧已在隐藏态完成呈现并提交至 DComp 且无待决事实重绘，
                    // 清除系统更新区域避免重复 `WM_PAINT`。
                    unsafe {
                        let _ = ValidateRect(Some(hwnd), None);
                    }
                } else {
                    // 预渲染帧触发了 `facts_changed`（如虚拟滚动/浮层回流）：保留已提交表面与缓存，
                    // 绝不 `ValidateRect`，并补发一次无效化确保后续 `WM_PAINT` 消费第二遍事实。
                    crate::host::gpu::request_repaint(window);
                }
            }
        }
        if !preserved_surface {
            window.paint_requested = true;
            if show {
                // 重新显示后窗口内容不可信：按整个客户区回退重建一帧。
                window.paint.invalidate();
                window.persistent_target.invalidate();
                window.paint_region = false;
            }
        }
        if !show {
            window.staged_resize_frame = None;
            window.last_presented_geom = None;
            window.vblank_active = false;
            window.in_size_move = false;
            window.clear_pointer_transients();
            self.sync_vblank_state();
        } else if preserved_surface {
            // 隐藏态预渲染期间 `native.shown == false` 使用了定时器回退；显示后立即重挂 VBlank 节拍器。
            let _ = self.with_window(key, |host, win| {
                schedule_motion_frame(host, win);
                Ok(())
            });
        }
        if mark_others_dirty {
            // 路由关闭期间其它窗口可能收到但跳过了重绘消息；保留刚完成干净预渲染窗口的状态，仅标脏其余窗口。
            for (&other_key, other) in &mut self.windows {
                if clean_pre_render && other_key == key {
                    continue;
                }
                other.paint_requested = true;
            }
        }
        clean_pre_render
    }
}
