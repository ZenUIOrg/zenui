//! Win11 合成器时钟动态加载与 Win10 后台线程 `DwmFlush` 非阻塞帧节拍。
//!
//! 严禁静态导入 `DCompositionWaitForCompositorClock` / `DCompositionBoostCompositorClock`：
//! 一律通过 `LoadLibraryExW("dcomp.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress`
//! 在运行期按需解析，确保同一可执行文件在 Windows 10 上正常启动并安全回退至后台 `DwmFlush` 线程
//! （永不阻塞 UI 主线程）。

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForSingleObject};
use windows::core::{BOOL, HRESULT, s, w};

// SAFETY: 函数指针类型签名与 Windows 11 `dcomp.dll` 导出函数 `DCompositionWaitForCompositorClock`
// (`stdcall`/`system` ABI) 精确一致，仅在 `GetProcAddress` 解析成功后经安全封装调用。
type WaitForCompositorClockFn =
    unsafe extern "system" fn(count: u32, handles: *const HANDLE, timeout_in_ms: u32) -> u32;
// SAFETY: 函数指针类型签名与 Windows 11 `dcomp.dll` 导出函数 `DCompositionBoostCompositorClock` 精确一致。
type BoostCompositorClockFn = unsafe extern "system" fn(enable: BOOL) -> HRESULT;

/// 合成器时钟当前生效的实现模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompositorClockMode {
    /// Windows 11 Build 22000+ 原生动态解析的 `DCompositionWaitForCompositorClock`。
    Win11CompositorClock,
    /// Windows 10 回退：独立后台线程执行 `DwmFlush` 并通过事件句柄向主线程报告 VBlank。
    Win10DwmFlushThread,
}

/// 等待合成器时钟的结果分类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockWaitOutcome {
    /// 合成器时钟节拍已到达。
    CompositorTick,
    /// 在 `timeout_ms` 上限内未等到节拍。
    Timeout,
    /// 底层系统调用失败（调用方应退化至普通非阻塞调度）。
    Failed,
}

struct Win11DynamicClock {
    module: HMODULE,
    wait_fn: WaitForCompositorClockFn,
    boost_fn: Option<BoostCompositorClockFn>,
}

// SAFETY: `HMODULE` 与动态解析的函数指针均为进程级只读符号，跨线程调用线程安全；
// `Drop` 仅在唯一所有权释放时调用一次 `FreeLibrary`。
unsafe impl Send for Win11DynamicClock {}
// SAFETY: 同上，两个导出函数本身为线程安全的 Win32 API。
unsafe impl Sync for Win11DynamicClock {}

impl Drop for Win11DynamicClock {
    fn drop(&mut self) {
        if !self.module.is_invalid() {
            // SAFETY: `self.module` 由 `LoadLibraryExW` 成功返回且仅在此处释放一次。
            let _ = unsafe { FreeLibrary(self.module) };
        }
    }
}

struct SendHandle(HANDLE);

// SAFETY: Win32 Event `HANDLE` 是内核对象句柄，可安全在主线程与后台节拍线程间共享等待与发信。
unsafe impl Send for SendHandle {}
// SAFETY: 同上，`SetEvent` / `WaitForSingleObject` 对同一 Event 句柄并发安全。
unsafe impl Sync for SendHandle {}

impl Drop for SendHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` 由 `CreateEventW` 创建且归本结构体独占释放。
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct Win10DwmFallback {
    wake_worker: Arc<SendHandle>,
    vblank_done: Arc<SendHandle>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Win10DwmFallback {
    fn new() -> Option<Self> {
        // SAFETY: 创建两个无名自动重置内核事件，句柄所有权立即交由 `SendHandle` RAII 托管。
        let wake_raw = unsafe { CreateEventW(None, false, false, None).ok()? };
        let wake_worker = Arc::new(SendHandle(wake_raw));
        // SAFETY: 同上。
        let done_raw = unsafe { CreateEventW(None, false, false, None).ok()? };
        let vblank_done = Arc::new(SendHandle(done_raw));
        let stop = Arc::new(AtomicBool::new(false));

        let wake_bg = Arc::clone(&wake_worker);
        let done_bg = Arc::clone(&vblank_done);
        let stop_bg = Arc::clone(&stop);

        let worker = thread::Builder::new()
            .name(String::from("zenui-dx12-dwm-clock"))
            .spawn(move || {
                while !stop_bg.load(Ordering::Acquire) {
                    // SAFETY: 等待由 `SendHandle` 托管的有效自动重置事件。
                    let _ = unsafe { WaitForSingleObject(wake_bg.0, 250) };
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    // SAFETY: 在独立后台线程执行 `DwmFlush`，绝不阻塞 UI 主线程；无桌面合成环境时忽略错误。
                    let _ = unsafe { DwmFlush() };
                    // SAFETY: 通知等待方本次 VBlank 已完成。
                    let _ = unsafe { SetEvent(done_bg.0) };
                }
            })
            .ok()?;

        Some(Self {
            wake_worker,
            vblank_done,
            stop,
            worker: Some(worker),
        })
    }

    fn wait(&self, timeout_ms: u32) -> ClockWaitOutcome {
        // SAFETY: 唤醒后台 `DwmFlush` 线程并在 `timeout_ms` 上限内等待完成事件。
        unsafe {
            let _ = SetEvent(self.wake_worker.0);
            let res = WaitForSingleObject(self.vblank_done.0, timeout_ms);
            if res == WAIT_OBJECT_0 {
                ClockWaitOutcome::CompositorTick
            } else if res == WAIT_TIMEOUT {
                ClockWaitOutcome::Timeout
            } else {
                ClockWaitOutcome::Failed
            }
        }
    }
}

impl Drop for Win10DwmFallback {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // SAFETY: 唤醒后台线程使其立即检查 `stop` 标志并退出。
        let _ = unsafe { SetEvent(self.wake_worker.0) };
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

enum ClockImpl {
    Win11(Win11DynamicClock),
    Win10(Win10DwmFallback),
    Unavailable,
}

/// Win11 / Win10 兼容低延迟合成器节拍器。
pub struct CompositorClock {
    inner: ClockImpl,
}

impl CompositorClock {
    /// 按当前操作系统动态探测并初始化合成器时钟（优先 Win11 动态符号，不可用时自动退回 Win10 后台 `DwmFlush`）。
    #[must_use]
    pub fn new() -> Self {
        if let Some(win11) = Self::try_load_win11() {
            return Self {
                inner: ClockImpl::Win11(win11),
            };
        }
        Self::new_dwm_fallback()
    }

    /// 显式构造 Win10 后台 `DwmFlush` 回退实例（供 Win11 主机上验证 Win10 回退路径使用）。
    #[must_use]
    pub fn new_dwm_fallback() -> Self {
        match Win10DwmFallback::new() {
            Some(fb) => Self {
                inner: ClockImpl::Win10(fb),
            },
            None => Self {
                inner: ClockImpl::Unavailable,
            },
        }
    }

    fn try_load_win11() -> Option<Win11DynamicClock> {
        // SAFETY: 仅从 `SYSTEM32` 安全目录加载系统 `dcomp.dll` 并按精确导出名解析函数地址；
        // 若符号缺失立即调用 `FreeLibrary` 归还模块引用计数。
        unsafe {
            let module =
                LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let wait_ptr = GetProcAddress(module, s!("DCompositionWaitForCompositorClock"));
            let Some(wait_raw) = wait_ptr else {
                let _ = FreeLibrary(module);
                return None;
            };
            let wait_fn: WaitForCompositorClockFn = std::mem::transmute::<
                *const c_void,
                WaitForCompositorClockFn,
            >(wait_raw as *const c_void);
            let boost_fn =
                GetProcAddress(module, s!("DCompositionBoostCompositorClock")).map(|boost_raw| {
                    std::mem::transmute::<*const c_void, BoostCompositorClockFn>(
                        boost_raw as *const c_void,
                    )
                });
            Some(Win11DynamicClock {
                module,
                wait_fn,
                boost_fn,
            })
        }
    }

    /// 返回当前生效的时钟实现模式。
    #[must_use]
    pub const fn mode(&self) -> CompositorClockMode {
        match self.inner {
            ClockImpl::Win11(_) => CompositorClockMode::Win11CompositorClock,
            ClockImpl::Win10(_) | ClockImpl::Unavailable => {
                CompositorClockMode::Win10DwmFlushThread
            }
        }
    }

    /// 在有界超时 `timeout_ms` 毫秒内等待下一个合成器节拍。
    #[must_use]
    pub fn wait(&self, timeout_ms: u32) -> ClockWaitOutcome {
        match &self.inner {
            ClockImpl::Win11(w11) => {
                // SAFETY: 调用 `dcomp.dll` 动态解析的 `DCompositionWaitForCompositorClock`，
                // 不传递外部事件句柄（`count = 0, handles = null`），返回值按 Win32 文档判定。
                let res = unsafe { (w11.wait_fn)(0, std::ptr::null(), timeout_ms) };
                if res == WAIT_OBJECT_0.0 {
                    ClockWaitOutcome::CompositorTick
                } else if res == WAIT_TIMEOUT.0 {
                    ClockWaitOutcome::Timeout
                } else {
                    ClockWaitOutcome::Failed
                }
            }
            ClockImpl::Win10(fb) => fb.wait(timeout_ms),
            ClockImpl::Unavailable => ClockWaitOutcome::Failed,
        }
    }

    /// 请求提升或恢复合成器时钟刷新率（仅 Win11 可用，Win10 上返回 `false`）。
    pub fn set_boost(&self, enable: bool) -> bool {
        match &self.inner {
            ClockImpl::Win11(w11) => {
                let Some(boost_fn) = w11.boost_fn else {
                    return false;
                };
                // SAFETY: `boost_fn` 指向 `dcomp.dll` 导出的 `DCompositionBoostCompositorClock`。
                let hr = unsafe { boost_fn(BOOL::from(enable)) };
                hr.is_ok()
            }
            ClockImpl::Win10(_) | ClockImpl::Unavailable => false,
        }
    }
}

impl Default for CompositorClock {
    fn default() -> Self {
        Self::new()
    }
}
