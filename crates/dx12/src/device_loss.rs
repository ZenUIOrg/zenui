//! 原生 Direct3D 12 零轮询异步设备移除监听与一次性丢失回调槽（ADR-0017）。
//!
//! 通过 `ID3D12Fence::SetEventOnCompletion(u64::MAX, event)` 配合 Win32 线程池
//! `RegisterWaitForSingleObject(..., WT_EXECUTEONLYONCE)` 在无渲染空闲期间也能实时捕获
//! GPU TDR / 驱动重置 / `DXGI_ERROR_DEVICE_REMOVED`；析构时严格先经
//! `UnregisterWaitEx(..., INVALID_HANDLE_VALUE)` 等待全部在途回调退出，再释放围栏与事件句柄。

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, RegisterWaitForSingleObject, UnregisterWaitEx, WT_EXECUTEONLYONCE,
};
use zenui_gpu::{DeviceLossEvent, DeviceLossReason};

use crate::conv::classify_device_removed_reason;
use crate::device::Dx12Device;

type DeviceLostCallback = Box<dyn FnOnce(String) + Send>;

/// 跨线程共享的设备丢失一次性回调槽（绝不持有 `Dx12DeviceInner`，避免在线程池回调内析构设备死锁）。
pub(crate) struct DeviceLossSlot {
    lost: AtomicBool,
    reason: Mutex<Option<String>>,
    callback: Mutex<Option<DeviceLostCallback>>,
}

impl DeviceLossSlot {
    pub(crate) fn new() -> Self {
        Self {
            lost: AtomicBool::new(false),
            reason: Mutex::new(None),
            callback: Mutex::new(None),
        }
    }

    pub(crate) fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub(crate) fn reason(&self) -> Option<String> {
        self.reason
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub(crate) fn fire(&self, message: String) {
        if let Ok(mut slot) = self.reason.lock()
            && slot.is_none()
        {
            *slot = Some(message.clone());
        }
        self.lost.store(true, Ordering::Release);
        let cb = self
            .callback
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take();
        if let Some(cb) = cb {
            cb(message);
        }
    }
}

/// 基于 `ID3D12Fence::SetEventOnCompletion(u64::MAX)` + `RegisterWaitForSingleObject` 的异步设备移除监听器。
///
/// 析构顺序不可调换：`Drop` 先调用 `UnregisterWaitEx(wait_handle, INVALID_HANDLE_VALUE)` 等待全部在途回调退出，
/// 随后释放 `removal_fence`，最后关闭 `removal_event` 并归还 `_ctx_slot`。
pub(crate) struct DeviceRemovalWatcher {
    wait_handle: HANDLE,
    removal_fence: Option<ID3D12Fence>,
    removal_event: HANDLE,
    _ctx_slot: Arc<DeviceLossSlot>,
}

// SAFETY: `HANDLE` 与 `ID3D12Fence` 均在唯一所有权下随 `Dx12DeviceInner` 安全跨线程迁移与注销。
unsafe impl Send for DeviceRemovalWatcher {}

impl DeviceRemovalWatcher {
    fn arm(device: &Dx12Device, slot: Arc<DeviceLossSlot>) -> Option<Self> {
        // SAFETY: 为当前活跃 `ID3D12Device` 创建独立移除围栏与手动重置事件，注册 `u64::MAX` 设备移除信号。
        unsafe {
            let removal_fence: ID3D12Fence = device
                .raw_device()
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .ok()?;
            let removal_event = CreateEventW(None, true, false, None).ok()?;
            if removal_fence
                .SetEventOnCompletion(u64::MAX, removal_event)
                .is_err()
            {
                drop(removal_fence);
                let _ = CloseHandle(removal_event);
                return None;
            }
            let ctx_ptr = Arc::as_ptr(&slot).cast::<c_void>();
            let mut wait_handle = HANDLE::default();
            if RegisterWaitForSingleObject(
                &mut wait_handle,
                removal_event,
                Some(on_d3d12_device_removed),
                Some(ctx_ptr),
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
            .is_err()
            {
                drop(removal_fence);
                let _ = CloseHandle(removal_event);
                return None;
            }
            Some(Self {
                wait_handle,
                removal_fence: Some(removal_fence),
                removal_event,
                _ctx_slot: slot,
            })
        }
    }
}

impl Drop for DeviceRemovalWatcher {
    fn drop(&mut self) {
        if !self.wait_handle.is_invalid() {
            // SAFETY: 传入 `INVALID_HANDLE_VALUE` 阻塞直至全部在途回调退出并确保永不再次触发，
            // 从而保证 `_ctx_slot` 与 `removal_event` 在整个回调生命周期内绝对有效。
            let _ = unsafe { UnregisterWaitEx(self.wait_handle, Some(INVALID_HANDLE_VALUE)) };
            self.wait_handle = HANDLE::default();
        }
        // 先释放 `ID3D12Fence`，再关闭事件句柄，防止待决事件回调访问已关闭句柄。
        self.removal_fence = None;
        if !self.removal_event.is_invalid() {
            // SAFETY: `removal_event` 由本结构创建且仅在此处关闭一次。
            let _ = unsafe { CloseHandle(self.removal_event) };
            self.removal_event = HANDLE::default();
        }
    }
}

// SAFETY: 由 Win32 线程池经 `RegisterWaitForSingleObject` 回调；`context` 指向 `DeviceRemovalWatcher::_ctx_slot`
// 持有的 `DeviceLossSlot`，且 `DeviceRemovalWatcher::drop` 通过 `UnregisterWaitEx(..., INVALID_HANDLE_VALUE)`
// 保证回调返回前该指针持续存活。
unsafe extern "system" fn on_d3d12_device_removed(context: *mut c_void, _timed_out: bool) {
    if context.is_null() {
        return;
    }
    // SAFETY: 同上，只读借用共享原子/互斥槽位并触发轻量丢失信号；捕获任何回调 panic 防止跨越 FFI 展开。
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let slot = unsafe { &*context.cast::<DeviceLossSlot>() };
        slot.fire(String::from(
            "ID3D12Device removed (asynchronous fence u64::MAX signal)",
        ));
    }));
}

impl Dx12Device {
    /// 注册一次性设备丢失回调（当底层 D3D12 触发 TDR/移除或 [`Self::notify_device_lost`] 被调用时触发）。
    ///
    /// 回调须保持轻量（例如置位信号并 `PostMessageW`），禁止在回调内同步释放当前 [`Dx12Device`]。
    pub fn set_device_lost_callback(&self, cb: impl FnOnce(String) + Send + 'static) {
        {
            let mut slot = self
                .inner
                .loss_slot
                .callback
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            *slot = Some(Box::new(cb));
        }
        if let Some(ev) = self.poll_device_loss_impl() {
            self.inner.loss_slot.fire(ev.message);
            return;
        }
        let armed = {
            let mut watcher = self
                .inner
                .removal_watcher
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if watcher.is_none() {
                *watcher = DeviceRemovalWatcher::arm(self, Arc::clone(&self.inner.loss_slot));
            }
            watcher.is_some()
        };
        if !armed && let Some(ev) = self.poll_device_loss_impl() {
            self.inner.loss_slot.fire(ev.message);
        }
    }

    /// 显式标记设备丢失并立即触发已注册的一次性丢失回调（供呈现/提交错误级联与 ADR-0017 恢复测试使用）。
    pub fn notify_device_lost(&self, reason: impl Into<String>) {
        self.inner.loss_slot.fire(reason.into());
    }

    /// 查询底层 `ID3D12Device` 硬件队列是否仍存活（严格检查 `GetDeviceRemovedReason() == S_OK`）。
    ///
    /// 与 [`Self::poll_device_loss`] 区分：软件注入的 [`Self::notify_device_lost`] 不会令
    /// 真实 GPU 队列停止执行，析构与交换链解绑仍须据此排空在途命令防止 `OBJECT_DELETED_WHILE_STILL_IN_USE`。
    #[must_use]
    pub fn is_hardware_device_alive(&self) -> bool {
        // SAFETY: `GetDeviceRemovedReason` 为无副作用的线程安全查询。
        unsafe { self.inner.device.GetDeviceRemovedReason() }.is_ok()
    }

    pub(crate) fn poll_device_loss_impl(&self) -> Option<DeviceLossEvent> {
        // SAFETY: `GetDeviceRemovedReason` 为无副作用的线程安全查询。
        let res = unsafe { self.inner.device.GetDeviceRemovedReason() };
        if let Err(err) = res {
            let msg = format!("ID3D12Device::GetDeviceRemovedReason returned {err}");
            self.inner.loss_slot.fire(msg.clone());
            return Some(DeviceLossEvent {
                epoch: self.inner.epoch,
                reason: classify_device_removed_reason(err.code()),
                message: msg,
            });
        }
        if self.inner.loss_slot.is_lost() {
            return Some(DeviceLossEvent {
                epoch: self.inner.epoch,
                reason: DeviceLossReason::Unknown,
                message: self
                    .inner
                    .loss_slot
                    .reason()
                    .unwrap_or_else(|| String::from("device marked lost")),
            });
        }
        None
    }
}
