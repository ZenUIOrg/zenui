//! Windows 剪贴板提供者与宿主编辑桥。
//!
//! 宿主通过 [`ClipboardProvider`] 这个 seam 读写剪贴板；可见宿主安装
//! `CF_UNICODETEXT` 原生实现，隐藏宿主默认没有 provider，CI 不触碰系统
//! 剪贴板。剪贴板失败对用户是静默无操作，不产生 `HostError`，也不改写
//! 文本。复制、剪切与粘贴只把 provider 的结果送进运行时文本编辑路径。

use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use zenui_runtime::prelude::*;

use crate::host::input::ignore_expected_dispatch;
use crate::host::{Host, HostError, WindowHost};

const OPEN_ATTEMPTS: usize = 5;
const OPEN_RETRY: Duration = Duration::from_millis(10);

// 能力契约由 `zenui-host` 定义；这里保留同名 re-export，既有
// `zenui_windows::ClipboardProvider` 与 crate 内 `crate::host::clipboard::*`
// 路径保持有效，原生实现实现的是同一组 trait。
pub use zenui_host::{ClipboardError, ClipboardProvider, multiline_text, single_line_text};

fn decode_utf16(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// 原生 `CF_UNICODETEXT` provider。
pub(crate) struct NativeClipboard;

impl ClipboardProvider for NativeClipboard {
    fn read_text(&mut self) -> Result<Option<String>, ClipboardError> {
        read_windows_clipboard()
    }

    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        write_windows_clipboard(text)
    }
}

/// 打开剪贴板；成功后由 guard 保证每条路径都关闭。
struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // 安全：只关闭本线程已获得的剪贴板所有权；失败没有可恢复状态。
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn open_clipboard() -> Result<ClipboardGuard, ClipboardError> {
    for attempt in 0..OPEN_ATTEMPTS {
        // 安全：OpenClipboard 只操作当前线程；失败表示别的进程短暂持有剪贴板。
        if unsafe { OpenClipboard(None) }.is_ok() {
            return Ok(ClipboardGuard);
        }
        if attempt + 1 < OPEN_ATTEMPTS {
            std::thread::sleep(OPEN_RETRY);
        }
    }
    Err(ClipboardError::new(
        "OpenClipboard failed after bounded retries",
    ))
}

fn read_windows_clipboard() -> Result<Option<String>, ClipboardError> {
    let _guard = open_clipboard()?;
    // 安全：格式名是系统常量；返回的 HANDLE 由剪贴板拥有，不能释放。
    let handle = match unsafe { GetClipboardData(u32::from(CF_UNICODETEXT.0)) } {
        Ok(handle) if !handle.is_invalid() => handle,
        _ => return Ok(None),
    };
    let memory = HGLOBAL(handle.0);
    // 安全：锁定的缓冲在 GlobalUnlock 前有效；只读取 GlobalSize 范围内的 u16。
    let pointer = unsafe { GlobalLock(memory) } as *const u16;
    if pointer.is_null() {
        return Err(ClipboardError::new("GlobalLock failed for clipboard text"));
    }
    let units = unsafe { GlobalSize(memory) } / 2;
    let mut utf16 = Vec::with_capacity(units);
    for index in 0..units {
        // 安全：index < units，且剪贴板缓冲至少容纳 GlobalSize 字节。
        let unit = unsafe { *pointer.add(index) };
        if unit == 0 {
            break;
        }
        utf16.push(unit);
    }
    // 安全：与上面的 GlobalLock 配对；文本已复制到本地 Vec。
    unsafe {
        let _ = GlobalUnlock(memory);
    }
    Ok(Some(decode_utf16(&utf16)))
}

fn write_windows_clipboard(text: &str) -> Result<(), ClipboardError> {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes = utf16.len() * 2;
    let _guard = open_clipboard()?;
    // 安全：清空与写入都发生在本线程持有剪贴板期间。
    unsafe { EmptyClipboard() }.map_err(|error| ClipboardError::new(error.to_string()))?;
    // 安全：GMEM_MOVEABLE 由系统分配；成功交给 SetClipboardData 后不再释放。
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
        .map_err(|error| ClipboardError::new(error.to_string()))?;
    // 安全：锁定的缓冲在 GlobalUnlock 前有效；复制 utf16.len() 个 u16。
    let pointer = unsafe { GlobalLock(memory) } as *mut u16;
    if pointer.is_null() {
        // 安全：分配仍由本函数拥有。
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err(ClipboardError::new("GlobalLock failed for clipboard text"));
    }
    // 安全：目标至少 GlobalSize 字节，源是本地 Vec。
    unsafe {
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), pointer, utf16.len());
        let _ = GlobalUnlock(memory);
    }
    // 安全：成功后剪贴板拥有内存；失败路径仍由本函数释放。
    match unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))) } {
        Ok(_) => Ok(()),
        Err(error) => {
            // 安全：SetClipboardData 失败时系统未接管内存。
            let _ = unsafe { GlobalFree(Some(memory)) };
            Err(ClipboardError::new(error.to_string()))
        }
    }
}

impl Host {
    /// 安装或替换剪贴板 provider。
    ///
    /// 可见宿主默认安装原生 `CF_UNICODETEXT` provider；隐藏宿主默认没有，
    /// 因此 CI 不触碰系统剪贴板。读失败、写失败与 provider panic 都被宿主
    /// 当作静默无操作，不产生 [`HostError`]。
    pub fn set_clipboard_provider(&mut self, provider: impl ClipboardProvider + 'static) {
        self.clipboard = Some(Box::new(provider));
    }

    /// 把聚焦输入的已提交选区写入剪贴板；不派发 `on:input`。
    pub(super) fn copy_selection(&mut self, snapshot: &PresentationSnapshot, focused: NodeId) {
        let _ = self.write_selection(snapshot, focused);
    }

    /// 读取 provider 的文本；没有 provider、读取失败或 panic 都返回 `None`。
    ///
    /// 右键菜单与 Ctrl+V 共用同一条读取路径：失败是静默无操作，不会让
    /// 菜单命令变成宿主错误。
    pub(super) fn read_clipboard_text(&mut self) -> Option<String> {
        let provider = self.clipboard.as_mut()?;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| provider.read_text()))
            .ok()
            .and_then(Result::ok)
            .flatten()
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
        // 密码模式的明文不进入剪贴板；剪切因此也是无操作。
        if element.password() {
            return false;
        }
        let Some(selected) = element.selected_text() else {
            return false;
        };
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
        // 多行输入保留换行与制表符；单行输入继续丢弃控制字符。
        let multiline = self
            .runtime
            .presentation_of(window.ctx)
            .ok()
            .and_then(|snapshot| snapshot.node(focused).map(|element| element.multiline()))
            .unwrap_or(false);
        let filtered = if multiline {
            multiline_text(&text)
        } else {
            single_line_text(&text)
        };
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_line_text_drops_controls_and_keeps_unicode() {
        assert_eq!(single_line_text("a\r\nb\0c\td"), "abcd");
        assert_eq!(single_line_text("你好🙂 x"), "你好🙂 x");
        assert_eq!(single_line_text("\r\n\t\0"), "");
    }

    #[test]
    fn invalid_utf16_decodes_with_replacement_characters() {
        let decoded = decode_utf16(&[0xD800, 0x0061]);
        assert_eq!(decoded, "\u{FFFD}a");
    }
}
