//! 原生窗口可见性同步、零白屏隐藏态预渲染协议、启动追踪与注册表字体缺席核验。
//!
//! 负责将运行时窗口可见状态同步至 Win32 `ShowWindow`，并在可见宿主首次揭幕前
//! 于隐藏态完成首帧渲染、交换链提交、DComp 视觉提交与有界 GPU 围栏等待，同时借助
//! `DWMWA_CLOAK` + `DwmFlush()` 确保首次揭幕零白屏闪烁。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_ITEMS};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DwmFlush, DwmIsCompositionEnabled, DwmSetWindowAttribute,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_EXPAND_SZ, REG_SAM_FLAGS, REG_SZ, RegCloseKey, RegEnumValueW, RegOpenKeyExW,
};
use windows::core::PWSTR;

use super::*;

/// 环境变量 `ZENUI_STARTUP_TRACE=1` 开启时向 stderr 输出零开销毫秒级启动阶段时间戳。
pub(in crate::host) fn trace_startup(stage: &str) {
    static START: OnceLock<Option<Instant>> = OnceLock::new();
    let start =
        START.get_or_init(|| std::env::var_os("ZENUI_STARTUP_TRACE").map(|_| Instant::now()));
    if let Some(t0) = start {
        eprintln!(
            "[zenui-startup] {:>7.2}ms {stage}",
            t0.elapsed().as_secs_f64() * 1000.0
        );
    }
}

/// 进程级一次性核验 Windows 注册表（`HKLM` + `HKCU` `Fonts`）与字体目录中是否安装了
/// Tailwind `--font-mono` 的 macOS 前缀族（`SFMono-Regular`/`Menlo`/`Monaco`）。
///
/// 仅在注册表键可读且两个注册表视图与系统/用户字体目录均确认缺席时，才将该族名加入
/// 启动快路径安全跳过白名单，确保 `font-mono` 在标准 Windows 上零 DirectWrite 扫描命中
/// `Consolas` 且对任何已安装字体 0 误判。
pub(in crate::host) fn verified_absent_mono_prefixes() -> Arc<[String]> {
    static ABSENT: OnceLock<Arc<[String]>> = OnceLock::new();
    Arc::clone(ABSENT.get_or_init(probe_absent_mono_prefixes))
}

fn probe_absent_mono_prefixes() -> Arc<[String]> {
    let mut found_sfmono = false;
    let mut found_menlo = false;
    let mut found_monaco = false;

    let mut check_name = |lower: &str| {
        if lower.contains("sfmono") || lower.contains("sf mono") || lower.contains("sf-mono") {
            found_sfmono = true;
        }
        if lower.contains("menlo") {
            found_menlo = true;
        }
        if lower.contains("monaco") {
            found_monaco = true;
        }
    };

    // 64 位与 32 位注册表视图均需完整枚举成功；任一意外错误（含权限拒绝或值名超长截断）均保守返回空集合（绝不猜测）。
    for sam in [KEY_READ | KEY_WOW64_64KEY, KEY_READ | KEY_WOW64_32KEY] {
        match scan_registry_fonts(HKEY_LOCAL_MACHINE, sam, &mut check_name) {
            Ok(true) => {}
            _ => return Arc::from([] as [String; 0]),
        }
        // `HKCU\...\Fonts` 在无用户级安装字体时合法不存在（`ERROR_FILE_NOT_FOUND` -> `Ok(false)`），
        // 其余任何打开或枚举错误一律保守回退空集合。
        if scan_registry_fonts(HKEY_CURRENT_USER, sam, &mut check_name).is_err() {
            return Arc::from([] as [String; 0]);
        }
    }

    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    if !scan_font_dir(
        &PathBuf::from(sys_root).join("Fonts"),
        &mut check_name,
        true,
    ) {
        return Arc::from([] as [String; 0]);
    }
    let Some(local_app) = std::env::var_os("LOCALAPPDATA") else {
        return Arc::from([] as [String; 0]);
    };
    if !scan_font_dir(
        &PathBuf::from(local_app)
            .join("Microsoft")
            .join("Windows")
            .join("Fonts"),
        &mut check_name,
        false,
    ) {
        return Arc::from([] as [String; 0]);
    }

    let mut absent = Vec::with_capacity(3);
    if !found_sfmono {
        absent.push(String::from("SFMono-Regular"));
    }
    if !found_menlo {
        absent.push(String::from("Menlo"));
    }
    if !found_monaco {
        absent.push(String::from("Monaco"));
    }
    Arc::from(absent)
}

/// 枚举单个注册表字体键下的全部值名与字符串路径值：
/// - `Ok(true)`：成功完整枚举到 `ERROR_NO_MORE_ITEMS`；
/// - `Ok(false)`：键合法不存在（`ERROR_FILE_NOT_FOUND`）；
/// - `Err(())`：任一打开或枚举异常（含 `ERROR_MORE_DATA` / `ERROR_ACCESS_DENIED`），调用方须保守放弃白名单。
fn scan_registry_fonts(
    root: HKEY,
    sam: REG_SAM_FLAGS,
    on_lower_name: &mut impl FnMut(&str),
) -> Result<bool, ()> {
    let mut hkey = HKEY::default();
    // 安全：以只读权限打开标准 Windows 字体注册表键，成功后必定在退出前调用 `RegCloseKey`。
    let status = unsafe {
        RegOpenKeyExW(
            root,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts"),
            Some(0),
            sam,
            &mut hkey,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != ERROR_SUCCESS {
        return Err(());
    }

    let mut name_buf = [0_u16; 512];
    let mut data_buf = [0_u8; 1024];
    let mut index = 0_u32;
    let mut result = Ok(true);
    loop {
        let mut name_len = name_buf.len() as u32;
        let mut data_len = data_buf.len() as u32;
        let mut value_type = 0_u32;
        // 安全：`hkey` 为有效只读键，`name_buf`/`data_buf` 长度分别由 `name_len`/`data_len` 准确传入。
        let err = unsafe {
            RegEnumValueW(
                hkey,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut value_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if err == ERROR_NO_MORE_ITEMS {
            break;
        }
        if err != ERROR_SUCCESS {
            result = Err(());
            break;
        }
        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        on_lower_name(&name.to_ascii_lowercase());
        if (value_type == REG_SZ.0 || value_type == REG_EXPAND_SZ.0) && data_len >= 2 {
            let u16_count = (data_len as usize) / 2;
            let mut u16_data = Vec::with_capacity(u16_count);
            for &chunk in data_buf[..u16_count * 2].as_chunks::<2>().0 {
                let code = u16::from_le_bytes(chunk);
                if code == 0 {
                    break;
                }
                u16_data.push(code);
            }
            let path_val = String::from_utf16_lossy(&u16_data);
            on_lower_name(&path_val.to_ascii_lowercase());
        }
        let Some(next) = index.checked_add(1) else {
            result = Err(());
            break;
        };
        index = next;
    }
    // 安全：`hkey` 由本函数打开，此处唯一关闭。
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    result
}

fn scan_font_dir(dir: &Path, on_lower_name: &mut impl FnMut(&str), required: bool) -> bool {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(err) if !required && err.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let name = entry.file_name();
        on_lower_name(&name.to_string_lossy().to_ascii_lowercase());
    }
    true
}

/// RAII 守卫：在预渲染首次 `ShowWindow` 期间临时启用 `DWMWA_CLOAK = 1`，
/// 确保在 DWM 合成锁存 `content_surface` 前不露出空白窗口，且在任何退出路径必定解除隐藏。
struct DwmCloakGuard {
    hwnd: HWND,
    active: bool,
}

impl DwmCloakGuard {
    fn engage(hwnd: HWND) -> Self {
        // 安全：查询系统 DWM 合成开关并在可用时为有效 `hwnd` 设置 `DWMWA_CLOAK = 1`。
        let active = unsafe {
            if DwmIsCompositionEnabled().is_ok_and(|enabled| enabled.as_bool()) {
                let cloak: u32 = 1;
                DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAK,
                    (&raw const cloak).cast(),
                    size_of::<u32>() as u32,
                )
                .is_ok()
            } else {
                false
            }
        };
        Self { hwnd, active }
    }
}

impl Drop for DwmCloakGuard {
    fn drop(&mut self) {
        if self.active {
            let uncloak: u32 = 0;
            // 安全：`hwnd` 在守卫存活期间由窗口条目持有，解除 `DWMWA_CLOAK` 原子揭幕首帧。
            unsafe {
                let _ = DwmSetWindowAttribute(
                    self.hwnd,
                    DWMWA_CLOAK,
                    (&raw const uncloak).cast(),
                    size_of::<u32>() as u32,
                );
            }
        }
    }
}

impl Host {
    /// 先隐藏所有不再可见的原生窗口，再为待显示窗口预渲染首帧。
    pub(super) fn sync_hidden_visibility(&mut self) {
        let mut to_hide: Vec<&'static str> = Vec::new();
        for (&key, window) in &mut self.windows {
            let runtime_visible = self.runtime.window_visible(window.ctx);
            if !runtime_visible {
                window.scrollbar_drag = None;
                window.pending_scroll_events.clear();
            }
            let show = self.show_windows && runtime_visible;
            if window.native.shown && !show {
                to_hide.push(key);
            }
        }
        for key in to_hide {
            self.set_native_visible(key, false, false);
        }
    }

    /// 零白屏首帧协议：在 `ShowWindow(SW_SHOW)` 之前于隐藏态为待显示窗口完成首帧构建、
    /// 交换链呈现、DirectComposition 提交与有界 GPU 围栏等待；仅在可见宿主
    /// （`show_windows == true`）启用，隐藏模式与无头测试路径保持零变更。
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
        trace_startup("pre_render:start");
        self.drain_scroll_requests();
        let mut any_presented = false;
        for key in &pending {
            self.render_key(key)?;
            // 若首帧触发了 `facts_changed`（如初始锚点/行窗口回流），在 `ShowWindow` 之前
            // 立即收敛至多一次，避免首次显示后立刻陷入二次渲染阻塞。
            if self
                .windows
                .get(key)
                .is_some_and(|w| w.paint_requested && !w.close_requested)
            {
                self.render_key(key)?;
            }
            if let Some(window) = self.windows.get_mut(key) {
                if let Some(dcomp) = window.dcomp.as_ref() {
                    let _ = dcomp.commit();
                }
                let ready = !window.surface_needs_present && window.last_presented_geom.is_some();
                window.pre_rendered_for_show = ready;
                any_presented |= ready;
            }
        }
        trace_startup("pre_render:render_done");
        // 硬件 DX12 下等待极短有界围栏（首帧通常 < 1ms），确保首帧翻转包已落入 DWM 合成再揭幕。
        if any_presented && !self.adapter_is_warp {
            let _ = self.device.signal_and_wait_fence(8);
        }
        trace_startup("pre_render:fence_done");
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
        self.sync_native_window_focus();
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
        self.sync_native_window_focus();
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
            // 隐藏窗口不保留光标语义、焦点激活态、硬件离载视觉与闪烁定时器；重新显示后按新几何重新同步。
            window.cursor = Cursor::Default;
            window.offload.clear(window.dcomp.as_ref());
            if window.window_focused {
                window.window_focused = false;
                crate::host::preferences::bump_env_generation(window);
            }
            window.caret_visible = false;
            if let Some(timer) = window.blink_timer.take() {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
        } else if !activate {
            // 非激活显示（`SW_SHOWNA`）绝不抢占原生焦点，保持未激活态且不启闪烁定时器。
            if window.window_focused {
                window.window_focused = false;
                window.paint_requested = true;
                crate::host::preferences::bump_env_generation(window);
            }
            window.caret_visible = false;
            if let Some(timer) = window.blink_timer.take() {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
        }
        let hwnd = window.hwnd();
        let will_cloak = show && window.pre_rendered_for_show;
        let cmd = if !show {
            SW_HIDE
        } else if activate {
            SW_SHOW
        } else {
            SW_SHOWNA
        };
        let cloak_guard = will_cloak.then(|| DwmCloakGuard::engage(hwnd));
        if show {
            trace_startup("show:before_ShowWindow");
        }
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
        if show {
            trace_startup("show:after_ShowWindow");
        }
        if cloak_guard.as_ref().is_some_and(|g| g.active) {
            if let Some(window) = self.windows.get(key)
                && let Some(dcomp) = window.dcomp.as_ref()
            {
                let _ = dcomp.commit();
            }
            // 安全：等待一次 DWM 合成回扫使已提交的主内容表面在解除 `DWMWA_CLOAK` 前完成锁存，消除首帧白闪。
            unsafe {
                let _ = DwmFlush();
            }
            drop(cloak_guard);
            trace_startup("show:uncloaked");
        }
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
            window.pending_scroll_events.clear();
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
