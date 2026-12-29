//! `Dx12Surface` 与 `Dx12SurfaceFrame`：基于 `IDXGISwapChain3` (`DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`)
//! 实现 [`RenderSurface`]，完整集成 [`FlipSequentialDamageTracker`] 局部呈现 `Present1(pDirtyRects)`
//! 与色彩空间能力探测。

use std::ptr;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, DXGI_STATUS_OCCLUDED, HANDLE, HWND, RECT, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION, D3D12_RESOURCE_STATE_PRESENT, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_COLOR_SPACE_TYPE, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_ERROR_WAS_STILL_DRAWING, DXGI_PRESENT,
    DXGI_PRESENT_DO_NOT_WAIT, DXGI_PRESENT_PARAMETERS, DXGI_SCALING_NONE, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISwapChain3,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::Interface;
use zenui_gpu::{
    AcquireOutcome, ColorSpace, GpuError, PresentParams, RectU32, RenderDevice, RenderSurface,
    SurfaceAlphaMode, SurfaceConfig, TextureId, TextureUsages, TextureViewId,
};

use crate::conv::{map_win32_error, to_dxgi_alpha_mode, to_dxgi_color_space, to_dxgi_view_format};
use crate::device::Dx12Device;
use crate::present_state::{FlipSequentialDamageTracker, FlipSequentialPolicy, PresentPlan};

/// `sync_interval >= 1` 呈现前等待 DXGI 帧延迟信号量的有界上限（毫秒）。
///
/// 覆盖 24/30/60/120/240 Hz 显示器上最高 `sync_interval = 4` 的正常 VBlank 释放，
/// 同时防止满队情况下向 `Present1(sync_interval >= 1)` 提交导致永久阻塞。
const PRESENT_SYNC_WAIT_TIMEOUT_MS: u32 = 200;
/// `sync_interval == 0` 经 `DXGI_PRESENT_DO_NOT_WAIT` 遭遇短暂队列满时的有界重试上限。
const PRESENT_BACKPRESSURE_TIMEOUT_NOSYNC: Duration = Duration::from_millis(50);
/// 队列饱和重试时的短暂休眠间隔，避免空转占满 CPU。
const PRESENT_BACKPRESSURE_POLL_SLEEP: Duration = Duration::from_millis(2);
/// 单次 `Present1` 调用的可观测结果，明确区分真正入队翻转与推迟/遮挡。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentOutcome {
    /// `Present1` 返回 `S_OK`，后备缓冲已入队翻转且内部序列号已推进。
    Presented,
    /// 因 `DXGI_STATUS_OCCLUDED`、`DXGI_ERROR_WAS_STILL_DRAWING`、帧延迟信号量超时或裁剪后空脏区，
    /// 本次未向屏幕翻转；未提交脏区已保留在表面状态机中待后续重试。
    Deferred,
}

/// 交换链创建与 `ResizeBuffers` 必须一致保持的标志集（`FLIP_SEQUENTIAL` 可等待低延迟模式）。
const SWAP_CHAIN_FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;

/// 封装 `IDXGISwapChain2::GetFrameLatencyWaitableObject` 返回的内核句柄，析构时自动 `CloseHandle`。
struct WaitableHandle(HANDLE);

// SAFETY: Win32 可等待内核事件/信号量句柄可安全跨线程传递，且其状态访问受 `Dx12Surface` 独占借用保护。
unsafe impl Send for WaitableHandle {}
// SAFETY: `WaitForSingleObject` 对只读内核句柄线程安全。
unsafe impl Sync for WaitableHandle {}

impl WaitableHandle {
    fn from_swap_chain(swap_chain: &IDXGISwapChain3, buffer_count: u32) -> Result<Self, GpuError> {
        let max_latency = max_frame_latency_for(buffer_count);
        // SAFETY: `swap_chain` 带 `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT` 创建，
        // `SetMaximumFrameLatency` 与 `GetFrameLatencyWaitableObject` 均合法。
        let handle = unsafe {
            swap_chain
                .SetMaximumFrameLatency(max_latency)
                .map_err(|e| map_win32_error("IDXGISwapChain2::SetMaximumFrameLatency", e))?;
            swap_chain.GetFrameLatencyWaitableObject()
        };
        if handle.is_invalid() {
            return Err(GpuError::Validation {
                message: String::from(
                    "IDXGISwapChain2::GetFrameLatencyWaitableObject returned null handle",
                ),
            });
        }
        Ok(Self(handle))
    }

    fn wait(&self, timeout_ms: u32) -> Result<bool, GpuError> {
        // SAFETY: `self.0` 为有效可等待内核对象，在 `Drop` 前始终存活。
        let res = unsafe { WaitForSingleObject(self.0, timeout_ms) };
        if res == WAIT_OBJECT_0 {
            Ok(true)
        } else if res == WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(GpuError::FenceFailed {
                message: format!(
                    "WaitForSingleObject(frame_latency_waitable) failed: 0x{:08x}",
                    res.0
                ),
            })
        }
    }
}

impl Drop for WaitableHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: 句柄唯一归本结构所有，仅在析构时关闭一次。
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

const fn max_frame_latency_for(buffer_count: u32) -> u32 {
    let latency = buffer_count.saturating_sub(1);
    if latency < 1 {
        1
    } else if latency > 16 {
        16
    } else {
        latency
    }
}

/// 已获取的单帧交换链后备缓冲句柄；离开作用域前未调用 `present` 时自动回收句柄表槽位。
pub struct Dx12SurfaceFrame {
    device: Dx12Device,
    buffer_index: u32,
    texture: TextureId,
    view: TextureViewId,
    consumed: bool,
}

impl Dx12SurfaceFrame {
    /// 返回该帧对应的交换链后备缓冲下标（供 `FlipSequentialDamageTracker` 追踪）。
    #[must_use]
    pub const fn buffer_index(&self) -> u32 {
        self.buffer_index
    }

    fn release_handles(&mut self) {
        if !self.consumed {
            self.consumed = true;
            self.device.destroy_texture_view(self.view);
            self.device.destroy_texture(self.texture);
        }
    }
}

impl Drop for Dx12SurfaceFrame {
    fn drop(&mut self) {
        if !self.consumed {
            // 若已提交命令将未呈现的后备缓冲转离 `PRESENT`，归还前恢复至 `PRESENT` 保持下次 `acquire` 状态一致。
            let _ = self
                .device
                .ensure_texture_state_on_queue(self.texture, D3D12_RESOURCE_STATE_PRESENT);
        }
        self.release_handles();
    }
}

/// 原生 DXGI `FLIP_SEQUENTIAL` / `FLIP_DISCARD` 呈现表面（支持 DirectComposition 与 HWND 创建路径）。
pub struct Dx12Surface {
    /// 字段顺序不可调换：`back_buffers` 与 `waitable` 先于 `swap_chain` 释放，`swap_chain` 先于 `device` 释放。
    back_buffers: Vec<ID3D12Resource>,
    waitable: Option<WaitableHandle>,
    swap_chain: IDXGISwapChain3,
    swap_chain_flags: DXGI_SWAP_CHAIN_FLAG,
    is_flip_discard: bool,
    /// 当前是否已为下一帧持有 1 枚 DXGI 帧延迟信号量许可（幂等防重入且在 `OCCLUDED`/错误时保留）。
    frame_latency_permit_held: bool,
    config: SurfaceConfig,
    damage_tracker: FlipSequentialDamageTracker,
    device: Dx12Device,
}

impl Drop for Dx12Surface {
    fn drop(&mut self) {
        // 释放后备缓冲、可等待句柄与交换链前执行无 panic 队列排空（严格按底层硬件设备存活判定，
        // 不因软件注入的 `notify_device_lost` 跳过排空导致仍在执行的 GPU 命令访问已释放后备缓冲）。
        self.drain_gpu_queue(5_000);
        self.back_buffers.clear();
    }
}

impl Dx12Surface {
    /// 创建供 DirectComposition (`IDCompositionVisual::SetContent`) 使用的 `FLIP_SEQUENTIAL` 合成交换链表面
    /// （适用于可见硬件主窗口，支持精确 `R_cur` `Present1(pDirtyRects)` 局部呈现）。
    ///
    /// 调用方须在首次 `Present1` 前将 [`Self::raw_swap_chain`] 绑定至有效的 `IDCompositionVisual`
    /// 并经 `IDCompositionDevice::Commit` 提交视觉树；无桌面合成器的无头服务器环境下向未挂接的
    /// 合成交换链调用 `Present1` 会令命令队列中的翻转操作永久滞留。
    pub fn create_for_composition(
        device: &Dx12Device,
        config: SurfaceConfig,
    ) -> Result<Self, GpuError> {
        Self::create_composition_with_effect(device, config, false)
    }

    /// 创建供 DirectComposition 使用的 `FLIP_DISCARD`（Mailbox）合成交换链表面。
    ///
    /// 适用于始终执行 `sync_interval = 0` 全帧呈现的 WARP 软件适配器、隐藏宿主窗口、
    /// 4×4 防闪烁底衬与离载精灵图集：未消费的旧翻转帧由 DXGI 自动丢弃，不会在无 DWM 合成器的
    /// 隐藏/无头环境因 FIFO 翻转队列饱和而发生背压堆积或挂起。
    pub fn create_for_composition_discard(
        device: &Dx12Device,
        config: SurfaceConfig,
    ) -> Result<Self, GpuError> {
        Self::create_composition_with_effect(device, config, true)
    }

    fn create_composition_with_effect(
        device: &Dx12Device,
        config: SurfaceConfig,
        is_flip_discard: bool,
    ) -> Result<Self, GpuError> {
        if let Some(reason) = device.poll_device_loss() {
            return Err(GpuError::DeviceLost {
                message: reason.message,
            });
        }
        validate_surface_config(&config)?;
        let flags = if is_flip_discard {
            DXGI_SWAP_CHAIN_FLAG(0)
        } else {
            SWAP_CHAIN_FLAGS
        };
        let desc = build_swap_chain_desc(&config, DXGI_SCALING_STRETCH, is_flip_discard, flags);
        // SAFETY: `device.dxgi_factory()` 与 `device.raw_command_queue()` 均有效；创建合成交换链。
        let swap_chain: IDXGISwapChain3 = unsafe {
            let sc1 = device
                .dxgi_factory()
                .CreateSwapChainForComposition(device.raw_command_queue(), &desc, None)
                .map_err(|e| map_win32_error("CreateSwapChainForComposition", e))?;
            sc1.cast()
                .map_err(|e| map_win32_error("IDXGISwapChain1 -> IDXGISwapChain3", e))?
        };
        Self::finish_init(device.clone(), swap_chain, config, is_flip_discard, flags)
    }

    /// 创建绑定至已有 Win32 `HWND` 的 `FLIP_SEQUENTIAL` 交换链表面。
    ///
    /// # Safety
    /// 调用方须保证 `hwnd` 为有效窗口句柄且在本 `Dx12Surface` 整个存活期内保持存活。
    pub unsafe fn create_for_hwnd(
        device: &Dx12Device,
        hwnd: HWND,
        config: SurfaceConfig,
    ) -> Result<Self, GpuError> {
        if let Some(reason) = device.poll_device_loss() {
            return Err(GpuError::DeviceLost {
                message: reason.message,
            });
        }
        validate_surface_config(&config)?;
        if matches!(config.alpha_mode, SurfaceAlphaMode::PreMultiplied) {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "CreateSwapChainForHwnd does not support PreMultiplied alpha; use create_for_composition",
                ),
            });
        }
        let desc = build_swap_chain_desc(&config, DXGI_SCALING_NONE, false, SWAP_CHAIN_FLAGS);
        // SAFETY: 调用方已保证 `hwnd` 有效且存活；工厂与命令队列均由 `device` 持有。
        let swap_chain: IDXGISwapChain3 = unsafe {
            let sc1 = device
                .dxgi_factory()
                .CreateSwapChainForHwnd(device.raw_command_queue(), hwnd, &desc, None, None)
                .map_err(|e| map_win32_error("CreateSwapChainForHwnd", e))?;
            sc1.cast()
                .map_err(|e| map_win32_error("IDXGISwapChain1 -> IDXGISwapChain3", e))?
        };
        Self::finish_init(device.clone(), swap_chain, config, false, SWAP_CHAIN_FLAGS)
    }

    fn finish_init(
        device: Dx12Device,
        swap_chain: IDXGISwapChain3,
        config: SurfaceConfig,
        is_flip_discard: bool,
        swap_chain_flags: DXGI_SWAP_CHAIN_FLAG,
    ) -> Result<Self, GpuError> {
        let waitable = if is_flip_discard {
            None
        } else {
            Some(WaitableHandle::from_swap_chain(
                &swap_chain,
                config.buffer_count,
            )?)
        };
        let mut surface = Self {
            back_buffers: Vec::new(),
            waitable,
            swap_chain,
            swap_chain_flags,
            is_flip_discard,
            frame_latency_permit_held: false,
            config,
            damage_tracker: FlipSequentialDamageTracker::new(
                config.buffer_count as usize,
                FlipSequentialPolicy::default(),
            ),
            device,
        };
        surface.apply_color_space(&config)?;
        surface.refresh_back_buffers()?;
        Ok(surface)
    }

    /// 当底层 D3D12 硬件设备仍存活时排空本表面关联设备的主命令队列。
    ///
    /// 宿主在解除 `IDCompositionVisual::SetContent` 绑定并 `Commit` 之前必须先调用本方法，
    /// 防止在途合成翻转包在无头 WARP 上被孤立并永久阻塞 COM 释放。
    pub fn drain_gpu_queue(&self, timeout_ms: u32) {
        self.device.drain_gpu_queue(timeout_ms);
    }

    /// 显式有界等待 DXGI 帧延迟信号量（`true` 表示翻转队列已有空闲槽位，`false` 表示超时）。
    ///
    /// 本方法幂等记录已获取的帧延迟许可；同一帧后续调用 `present` / `present_with_damage`
    /// 会直接消费该许可而不再重复扣除内核信号量，避免双重等待导致的永久饥饿。
    pub fn wait_for_frame_latency(&mut self, timeout_ms: u32) -> Result<bool, GpuError> {
        let Some(waitable) = self.waitable.as_ref() else {
            return Ok(true);
        };
        if self.frame_latency_permit_held {
            return Ok(true);
        }
        let acquired = waitable.wait(timeout_ms)?;
        if acquired {
            self.frame_latency_permit_held = true;
        }
        Ok(acquired)
    }

    /// 返回底层 `IDXGISwapChain3` 引用（供宿主绑定至 `IDCompositionVisual::SetContent`）。
    #[must_use]
    pub fn raw_swap_chain(&self) -> &IDXGISwapChain3 {
        &self.swap_chain
    }

    /// 访问内置 `FLIP_SEQUENTIAL` 局部呈现状态机（只读）。
    #[must_use]
    pub fn damage_tracker(&self) -> &FlipSequentialDamageTracker {
        &self.damage_tracker
    }

    /// 显式执行统一共享重置（如退出 512px 缩放桶、合成器丢弃或显示器色彩变化时调用）。
    pub fn reset_damage_tracking(&mut self) {
        self.damage_tracker.reset_all();
    }

    /// 按当前已获取帧与本帧 `PersistentTarget` 增量规划 `FLIP_SEQUENTIAL` 局部/全帧呈现方案。
    #[must_use]
    pub fn plan_frame_present(
        &self,
        frame: &Dx12SurfaceFrame,
        frame_damage: &[RectU32],
        sync_interval: u32,
    ) -> PresentPlan {
        if self.is_flip_discard {
            return PresentPlan::FullFrame;
        }
        self.damage_tracker.plan_present(
            frame.buffer_index as usize,
            frame_damage,
            sync_interval,
            matches!(self.config.alpha_mode, SurfaceAlphaMode::PreMultiplied),
            (self.config.width, self.config.height),
        )
    }

    /// 遭遇遮挡、超时或跳过呈现时登记未提交脏区，保证后续帧绝不漏失像素。
    pub fn note_present_deferred(&mut self, frame_damage: &[RectU32]) {
        self.damage_tracker
            .note_present_deferred(frame_damage, (self.config.width, self.config.height));
    }

    /// 按 `FLIP_SEQUENTIAL` 双态协议提交呈现：将精确并集 `r_cur_dirty_rects` 传给 DXGI `Present1`，
    /// 而在呈现成功后仅将本帧 `PersistentTarget` 实际增量 `effective_frame_damage` 写入 `committed_damage_ring`。
    ///
    /// 当 `r_cur_dirty_rects` 为空时执行全帧呈现（`DirtyRectsCount = 0`），并在 `effective_frame_damage`
    /// 为空时自动按全屏范围登记历史增量；显式返回 [`PresentOutcome`] 以区分真正入队翻转与推迟/遮挡。
    pub fn present_with_damage(
        &mut self,
        frame: Dx12SurfaceFrame,
        effective_frame_damage: &[RectU32],
        r_cur_dirty_rects: &[RectU32],
        sync_interval: u32,
    ) -> Result<PresentOutcome, GpuError> {
        let is_full_frame = self.is_flip_discard || r_cur_dirty_rects.is_empty();
        let full_rect = [RectU32::new(0, 0, self.config.width, self.config.height)];
        let eff = if is_full_frame && effective_frame_damage.is_empty() {
            &full_rect[..]
        } else {
            effective_frame_damage
        };
        self.present_internal(
            frame,
            eff,
            r_cur_dirty_rects,
            sync_interval,
            is_full_frame,
            !self.is_flip_discard,
        )
    }

    /// 执行全帧呈现并显式返回 [`PresentOutcome`]（供直写交换链、4×4 底衬与离载图集调用）。
    pub fn present_full(
        &mut self,
        frame: Dx12SurfaceFrame,
        sync_interval: u32,
    ) -> Result<PresentOutcome, GpuError> {
        let full = [RectU32::new(0, 0, self.config.width, self.config.height)];
        self.present_internal(frame, &full, &[], sync_interval, true, false)
    }

    fn present_internal(
        &mut self,
        mut frame: Dx12SurfaceFrame,
        effective_frame_damage: &[RectU32],
        r_cur_dirty_rects: &[RectU32],
        sync_interval: u32,
        is_full_frame: bool,
        record_in_ring: bool,
    ) -> Result<PresentOutcome, GpuError> {
        if frame.device.epoch() != self.device.epoch() {
            // 交由 `Dx12SurfaceFrame::drop` 恢复原设备上的 `PRESENT` 状态后再销毁句柄。
            drop(frame);
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "surface present called with frame from another device epoch",
                ),
            });
        }
        if sync_interval > 4 {
            // 交由 `Dx12SurfaceFrame::drop` 恢复当前设备上的 `PRESENT` 状态后再销毁句柄。
            drop(frame);
            return Err(GpuError::InvalidDescriptor {
                message: format!("DXGI sync_interval {sync_interval} exceeds maximum 4"),
            });
        }
        if let Some(reason) = self.device.poll_device_loss() {
            drop(frame);
            self.damage_tracker.reset_all();
            return Err(GpuError::DeviceLost {
                message: reason.message,
            });
        }
        let transition_res = self
            .device
            .ensure_texture_state_on_queue(frame.texture, D3D12_RESOURCE_STATE_PRESENT);
        let cur_buf = frame.buffer_index as usize;
        frame.release_handles();
        transition_res?;

        let sw = self.config.width;
        let sh = self.config.height;
        let force_full_frame = self.is_flip_discard
            || is_full_frame
            || !self.damage_tracker.is_fully_warmed()
            || sync_interval == 0
            || matches!(self.config.alpha_mode, SurfaceAlphaMode::PreMultiplied);

        let rects: Vec<RECT> = if force_full_frame {
            Vec::new()
        } else {
            r_cur_dirty_rects
                .iter()
                .filter_map(|r| {
                    if r.is_empty() || r.x >= sw || r.y >= sh {
                        return None;
                    }
                    let right = r.x.saturating_add(r.width).min(sw);
                    let bottom = r.y.saturating_add(r.height).min(sh);
                    if right <= r.x || bottom <= r.y {
                        return None;
                    }
                    Some(RECT {
                        left: r.x as i32,
                        top: r.y as i32,
                        right: right as i32,
                        bottom: bottom as i32,
                    })
                })
                .collect()
        };

        // 若局部呈现传入非空脏矩形但夹紧至交换链边界后为空，直接跳过 `Present1`（绝不以 `DirtyRectsCount=0` 翻转未更新后备缓冲）。
        if !force_full_frame && rects.is_empty() {
            self.damage_tracker
                .note_present_deferred(effective_frame_damage, (sw, sh));
            return Ok(PresentOutcome::Deferred);
        }

        let dxgi_params = DXGI_PRESENT_PARAMETERS {
            DirtyRectsCount: rects.len() as u32,
            pDirtyRects: if rects.is_empty() {
                ptr::null_mut()
            } else {
                rects.as_ptr().cast_mut()
            },
            pScrollRect: ptr::null_mut(),
            pScrollOffset: ptr::null_mut(),
        };

        // `FLIP_DISCARD`（Mailbox）无帧延迟等待信号量，直接以 `DXGI_PRESENT(0)` 丢弃未消费旧帧；
        // `FLIP_SEQUENTIAL` 严格遵守 DXGI 规范：`sync_interval == 0` 使用 `DXGI_PRESENT_DO_NOT_WAIT`
        // 并配对 0ms 幂等许可获取，`sync_interval >= 1` 先经可等待信号量有界门控再 `DXGI_PRESENT(0)`。
        let hr = if self.is_flip_discard {
            // SAFETY: `dxgi_params.pDirtyRects` 为空且 `swap_chain` 有效。
            unsafe {
                self.swap_chain
                    .Present1(sync_interval, DXGI_PRESENT(0), &dxgi_params)
            }
        } else if sync_interval == 0 {
            let deadline = Instant::now() + PRESENT_BACKPRESSURE_TIMEOUT_NOSYNC;
            let res = loop {
                let _ = self.wait_for_frame_latency(0);
                // SAFETY: `dxgi_params.pDirtyRects` 在 `Present1` 调用期间存活且数量精确匹配。
                let attempt = unsafe {
                    self.swap_chain
                        .Present1(0, DXGI_PRESENT_DO_NOT_WAIT, &dxgi_params)
                };
                if attempt != DXGI_ERROR_WAS_STILL_DRAWING || Instant::now() >= deadline {
                    break attempt;
                }
                std::thread::sleep(PRESENT_BACKPRESSURE_POLL_SLEEP);
            };
            if res == S_OK {
                self.frame_latency_permit_held = false;
            }
            res
        } else {
            if !self.wait_for_frame_latency(PRESENT_SYNC_WAIT_TIMEOUT_MS)? {
                self.damage_tracker
                    .note_present_deferred(effective_frame_damage, (sw, sh));
                return Ok(PresentOutcome::Deferred);
            }
            // SAFETY: `dxgi_params.pDirtyRects` 在 `Present1` 调用期间存活且数量精确匹配。
            let res = unsafe {
                self.swap_chain
                    .Present1(sync_interval, DXGI_PRESENT(0), &dxgi_params)
            };
            if res == S_OK {
                self.frame_latency_permit_held = false;
            }
            res
        };
        if hr == DXGI_ERROR_WAS_STILL_DRAWING
            || hr == DXGI_STATUS_OCCLUDED
            || (hr.is_ok() && hr != S_OK)
        {
            self.damage_tracker
                .note_present_deferred(effective_frame_damage, (sw, sh));
            return Ok(PresentOutcome::Deferred);
        }
        if hr == DXGI_ERROR_DEVICE_REMOVED
            || hr == DXGI_ERROR_DEVICE_RESET
            || hr == DXGI_ERROR_DEVICE_HUNG
            || hr == DXGI_ERROR_DRIVER_INTERNAL_ERROR
        {
            self.damage_tracker.reset_all();
            return Err(GpuError::DeviceLost {
                message: format!("IDXGISwapChain1::Present1 returned 0x{:08x}", hr.0 as u32),
            });
        }
        if hr.is_err() {
            self.damage_tracker.reset_all();
            if let Some(reason) = self.device.poll_device_loss() {
                return Err(GpuError::DeviceLost {
                    message: reason.message,
                });
            }
            self.damage_tracker
                .note_present_deferred(effective_frame_damage, (sw, sh));
            return Err(GpuError::Validation {
                message: format!("IDXGISwapChain1::Present1 failed: 0x{:08x}", hr.0 as u32),
            });
        }

        // 仅在 `Present1` 返回 `S_OK` 后推进状态机并清空 `uncommitted_dirty`；
        // 非环路记录（`FLIP_DISCARD` 或通用 `RenderSurface::present`）按 `sync_interval = 0` 提交以清空脏区并重置环基线。
        let ring_sync = if record_in_ring && !self.is_flip_discard {
            sync_interval
        } else {
            0
        };
        self.damage_tracker
            .commit_present_ok(cur_buf, effective_frame_damage, ring_sync, (sw, sh));
        Ok(PresentOutcome::Presented)
    }

    fn validate_static_color_space(
        config: &SurfaceConfig,
    ) -> Result<DXGI_COLOR_SPACE_TYPE, GpuError> {
        let Some(dxgi_cs) = to_dxgi_color_space(config.color_space) else {
            return Err(GpuError::UnsupportedFeature {
                feature: format!(
                    "color space {:?} is not supported on Windows DXGI",
                    config.color_space
                ),
            });
        };
        if matches!(config.color_space, ColorSpace::PqBt2020)
            && (config.format != zenui_gpu::TextureFormat::Rgb10a2Unorm
                || !config.pq_bt2020_eligible(true))
        {
            return Err(GpuError::UnsupportedFeature {
                feature: String::from(
                    "PqBt2020 requires Opaque surface, Rgb10a2Unorm format, and WindowsColorMode::Hdr",
                ),
            });
        }
        Ok(dxgi_cs)
    }

    fn apply_color_space(&self, config: &SurfaceConfig) -> Result<(), GpuError> {
        let dxgi_cs = Self::validate_static_color_space(config)?;
        if matches!(config.color_space, ColorSpace::PqBt2020)
            && !config.pq_bt2020_eligible(self.supports_color_space(ColorSpace::PqBt2020))
        {
            return Err(GpuError::UnsupportedFeature {
                feature: String::from(
                    "PqBt2020 requires DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT on current swap chain format",
                ),
            });
        }
        // SAFETY: `self.swap_chain` 为有效 `IDXGISwapChain3`。
        unsafe {
            self.swap_chain
                .SetColorSpace1(dxgi_cs)
                .map_err(|e| map_win32_error("IDXGISwapChain3::SetColorSpace1", e))
        }
    }

    fn refresh_back_buffers(&mut self) -> Result<(), GpuError> {
        self.back_buffers.clear();
        let count = self.config.buffer_count;
        self.back_buffers.reserve(count as usize);
        for i in 0..count {
            // SAFETY: `i < BufferCount`，获取第 `i` 张后备缓冲的 COM 引用。
            let buf: ID3D12Resource = unsafe {
                self.swap_chain
                    .GetBuffer(i)
                    .map_err(|e| map_win32_error("IDXGISwapChain::GetBuffer", e))?
            };
            self.back_buffers.push(buf);
        }
        Ok(())
    }
}

impl RenderSurface<Dx12Device> for Dx12Surface {
    type Frame = Dx12SurfaceFrame;

    fn config(&self) -> &SurfaceConfig {
        &self.config
    }

    fn configure(&mut self, device: &Dx12Device, config: SurfaceConfig) -> Result<(), GpuError> {
        if device.epoch() != self.device.epoch() {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("surface configure called with a different Dx12Device epoch"),
            });
        }
        if let Some(reason) = device.poll_device_loss() {
            return Err(GpuError::DeviceLost {
                message: reason.message,
            });
        }
        validate_surface_config(&config)?;
        if config.alpha_mode != self.config.alpha_mode {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "DXGI ResizeBuffers cannot change SurfaceAlphaMode after swap chain creation",
                ),
            });
        }
        let _ = Self::validate_static_color_space(&config)?;

        // D3D12 `ResizeBuffers` 要求释放全部旧后备缓冲引用并排空 GPU 队列及延迟回收表。
        if !device.signal_and_wait_fence(5_000)? {
            return Err(GpuError::FenceFailed {
                message: String::from("timed out draining GPU fence before ResizeBuffers"),
            });
        }
        let prev_config = self.config;
        self.back_buffers.clear();

        // SAFETY: 所有后备缓冲 COM 引用已清空且 GPU 队列已排空，保持与创建时一致的 `swap_chain_flags` 安全调用 `ResizeBuffers`。
        let resize_res = unsafe {
            self.swap_chain.ResizeBuffers(
                config.buffer_count,
                config.width,
                config.height,
                to_dxgi_view_format(config.format),
                self.swap_chain_flags,
            )
        };
        if let Err(e) = resize_res {
            let _ = self.refresh_back_buffers();
            return Err(map_win32_error("IDXGISwapChain::ResizeBuffers", e));
        }

        // 在 `ResizeBuffers` 切换到新格式后再执行格式相关的 `CheckColorSpaceSupport`、`SetColorSpace1`
        // 与延迟深度更新；任一失败均回滚至旧配置并恢复后备缓冲引用，保证完全事务一致性。
        let post_resize = self.apply_color_space(&config).and_then(|()| {
            if self.waitable.is_some() && config.buffer_count != prev_config.buffer_count {
                // SAFETY: `self.swap_chain` 带 `FRAME_LATENCY_WAITABLE_OBJECT` 标志创建，合法更新最大帧延迟。
                unsafe {
                    self.swap_chain
                        .SetMaximumFrameLatency(max_frame_latency_for(config.buffer_count))
                        .map_err(|e| map_win32_error("IDXGISwapChain2::SetMaximumFrameLatency", e))
                }
            } else {
                Ok(())
            }
        });
        if let Err(err) = post_resize {
            // SAFETY: 当前 `self.back_buffers` 为空，安全回滚交换链尺寸与格式至 `prev_config`。
            let _ = unsafe {
                self.swap_chain.ResizeBuffers(
                    prev_config.buffer_count,
                    prev_config.width,
                    prev_config.height,
                    to_dxgi_view_format(prev_config.format),
                    self.swap_chain_flags,
                )
            };
            let _ = self.apply_color_space(&prev_config);
            let _ = self.refresh_back_buffers();
            self.damage_tracker
                .reset_with_buffer_count(prev_config.buffer_count as usize);
            return Err(err);
        }

        // `ResizeBuffers` 复用同一底层 DXGI 可等待信号量而不恢复已消费许可，因此保留
        // `frame_latency_permit_held` 原值以维持与内核信号量计数的精确对应。
        self.config = config;
        self.damage_tracker
            .reset_with_buffer_count(config.buffer_count as usize);
        self.refresh_back_buffers()?;
        Ok(())
    }

    fn acquire_next_frame(&mut self) -> AcquireOutcome<Self::Frame> {
        if self.device.poll_device_loss().is_some() {
            return AcquireOutcome::DeviceLost;
        }
        // SAFETY: `self.swap_chain` 有效，查询当前后备缓冲索引无副作用。
        let buffer_index = unsafe { self.swap_chain.GetCurrentBackBufferIndex() };
        let Some(res) = self.back_buffers.get(buffer_index as usize).cloned() else {
            return AcquireOutcome::Outdated;
        };
        let usage =
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_DST | TextureUsages::COPY_SRC;
        match self.device.adopt_external_texture_resource(
            res,
            zenui_gpu::Extent3d::d2(self.config.width, self.config.height),
            self.config.format,
            usage,
            D3D12_RESOURCE_STATE_PRESENT,
            true,
        ) {
            Ok((texture, view)) => AcquireOutcome::Ok(Dx12SurfaceFrame {
                device: self.device.clone(),
                buffer_index,
                texture,
                view,
                consumed: false,
            }),
            Err(GpuError::DeviceLost { .. }) => AcquireOutcome::DeviceLost,
            Err(_) => AcquireOutcome::Validation,
        }
    }

    fn frame_handles(&self, frame: &Self::Frame) -> (TextureId, TextureViewId) {
        (frame.texture, frame.view)
    }

    fn present(&mut self, frame: Self::Frame, params: PresentParams<'_>) -> Result<(), GpuError> {
        if params.dirty_rects.is_empty() {
            let full = [RectU32::new(0, 0, self.config.width, self.config.height)];
            self.present_internal(
                frame,
                &full,
                &[],
                params.sync_interval,
                true,
                !self.is_flip_discard,
            )
            .map(|_| ())
        } else {
            // 通用 `RenderSurface::present` 仅传单一矩形切片无法区分 `effective_damage` 与 `R_cur`，
            // 为严守“绝不将合并后 `R_cur` 写回历史环”不变量，成功后按 `sync_interval = 0` 重置内部状态机；
            // 宿主精确局部呈现请使用 `plan_frame_present` + `present_with_damage`。
            self.present_internal(
                frame,
                params.dirty_rects,
                params.dirty_rects,
                params.sync_interval,
                false,
                false,
            )
            .map(|_| ())
        }
    }

    fn supports_color_space(&self, color_space: ColorSpace) -> bool {
        let Some(dxgi_cs) = to_dxgi_color_space(color_space) else {
            return false;
        };
        // SAFETY: `CheckColorSpaceSupport` 为只读能力查询。
        unsafe {
            self.swap_chain
                .CheckColorSpaceSupport(dxgi_cs)
                .map(|flags| {
                    (flags & (DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32)) != 0
                })
                .unwrap_or(false)
        }
    }
}

fn validate_surface_config(config: &SurfaceConfig) -> Result<(), GpuError> {
    if config.width == 0
        || config.height == 0
        || config.width > D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION
        || config.height > D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION
    {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "surface dimensions {}x{} must be within 1..={D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION}",
                config.width, config.height
            ),
        });
    }
    if !(2..=16).contains(&config.buffer_count) {
        return Err(GpuError::InvalidDescriptor {
            message: format!(
                "FLIP_SEQUENTIAL buffer_count {} must be in 2..=16",
                config.buffer_count
            ),
        });
    }
    match config.format {
        zenui_gpu::TextureFormat::Bgra8Unorm
        | zenui_gpu::TextureFormat::Rgba8Unorm
        | zenui_gpu::TextureFormat::Rgba16Float
        | zenui_gpu::TextureFormat::Rgb10a2Unorm => Ok(()),
        other => Err(GpuError::UnsupportedFormat { format: other }),
    }
}

fn build_swap_chain_desc(
    config: &SurfaceConfig,
    scaling: windows::Win32::Graphics::Dxgi::DXGI_SCALING,
    is_flip_discard: bool,
    flags: DXGI_SWAP_CHAIN_FLAG,
) -> DXGI_SWAP_CHAIN_DESC1 {
    DXGI_SWAP_CHAIN_DESC1 {
        Width: config.width,
        Height: config.height,
        Format: to_dxgi_view_format(config.format),
        Stereo: false.into(),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: config.buffer_count,
        Scaling: scaling,
        SwapEffect: if is_flip_discard {
            DXGI_SWAP_EFFECT_FLIP_DISCARD
        } else {
            DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL
        },
        AlphaMode: to_dxgi_alpha_mode(config.alpha_mode),
        Flags: flags.0 as u32,
    }
}

#[cfg(test)]
mod tests {
    use zenui_gpu::{
        ClearColor, ColorAttachment, ColorSpace, CommandRecorder, DeviceRequest, GpuError,
        LiveResourceCounts, LoadOp, PresentParams, RectU32, RenderBackend, RenderDevice,
        RenderPassDescriptor, RenderSurface, StoreOp, SurfaceAlphaMode, SurfaceConfig,
        TargetOpacityClass, TextureFormat, WindowsColorMode,
    };

    use crate::tests::warp_device;
    use crate::{ClockWaitOutcome, CompositorClock, Dx12Backend, Dx12Surface, PresentPlan};

    #[test]
    fn surface_composition_configure_rollback_and_full_then_partial_present() {
        let dev = warp_device();
        let cfg = SurfaceConfig::legacy_srgb8(64, 64);

        let Ok(mut surface) = Dx12Surface::create_for_composition(&dev, cfg) else {
            return;
        };

        // 1. 尝试非法 `PqBt2020`（Sdr 模式）与非法透明模式切换，均须拒绝并保持表面完好。
        let mut bad_cfg = cfg;
        bad_cfg.color_space = ColorSpace::PqBt2020;
        bad_cfg.format = TextureFormat::Rgb10a2Unorm;
        bad_cfg.windows_color_mode = WindowsColorMode::Sdr;
        assert!(matches!(
            surface.configure(&dev, bad_cfg),
            Err(GpuError::UnsupportedFeature { .. })
        ));
        let mut bad_alpha = cfg;
        bad_alpha.alpha_mode = SurfaceAlphaMode::PreMultiplied;
        assert!(matches!(
            surface.configure(&dev, bad_alpha),
            Err(GpuError::InvalidDescriptor { .. })
        ));

        // 2. 合法缩放配置（保持 `FRAME_LATENCY_WAITABLE_OBJECT`）。
        let mut resized = cfg;
        resized.width = 96;
        resized.height = 80;
        surface.configure(&dev, resized).expect("resize surface");
        assert_eq!(surface.config().width, 96);
        assert_eq!(surface.config().height, 80);

        // 3. 验证未呈现 `Dx12SurfaceFrame::drop` 恢复 `PRESENT` 状态。
        let f_dropped = surface
            .acquire_next_frame()
            .into_frame()
            .expect("acquire frame to drop");
        let (_, drop_view) = surface.frame_handles(&f_dropped);
        let mut rec = dev.create_command_recorder(Some("render unpresented backbuffer"));
        rec.begin_render_pass(&RenderPassDescriptor {
            label: Some("unpresented clear"),
            color_attachments: &[ColorAttachment {
                view: drop_view,
                load_op: LoadOp::Clear(ClearColor::BLACK),
                store_op: StoreOp::Store,
            }],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::OpaqueScanout,
        });
        rec.end_render_pass();
        dev.submit(dev.finish_recorder(rec))
            .expect("submit unpresented");
        drop(f_dropped);
        assert!(
            dev.signal_and_wait_fence(5_000)
                .expect("drain after unpresented frame")
        );

        // 4. 验证 `Dx12Surface: Send`、超越 `max_latency` 次数的幂等 `wait_for_frame_latency`
        // 与越界 `sync_interval > 4` 重复拒收不漏许可。
        fn assert_send<T: Send>() {}
        assert_send::<Dx12Surface>();
        let full_params = |sync_interval| PresentParams {
            dirty_rects: &[],
            sync_interval,
        };
        for i in 0..=resized.buffer_count {
            let timeout = if i == 0 { 50 } else { 0 };
            assert!(
                surface
                    .wait_for_frame_latency(timeout)
                    .expect("idempotent wait")
            );
        }
        for _ in 0..=resized.buffer_count {
            let f_bad = surface.acquire_next_frame().into_frame().expect("bad sync");
            assert!(matches!(
                surface.present(f_bad, full_params(5)),
                Err(GpuError::InvalidDescriptor { .. })
            ));
            assert!(
                surface
                    .wait_for_frame_latency(0)
                    .expect("permit survives invalid sync_interval")
            );
        }

        // 5. 未挂接 `IDCompositionTarget` 的合成交换链在无 DWM 的无头服务器 WARP 上调用 `Present1`
        // 会使翻转滞留于命令队列并阻塞队列析构；仅在存在硬件显示适配器且活跃 DWM 合成器时钟可触发时
        // 执行 `Present1(0)` 与多帧 `Present1(1)` 预热及精确 `R_cur` 局部呈现。
        let hw_probe = Dx12Backend::default().create_headless_device(&DeviceRequest::default());
        let has_active_desktop_dwm = hw_probe.is_ok_and(|hw| !hw.adapter_info().fallback)
            && CompositorClock::new().wait(100) == ClockWaitOutcome::CompositorTick;
        if has_active_desktop_dwm {
            let f_sync0 = surface.acquire_next_frame().into_frame().expect("sync0");
            surface
                .present(f_sync0, full_params(0))
                .expect("sync0 present");
            assert!(!surface.damage_tracker().is_fully_warmed());

            let mut active = true;
            for _ in 0..resized.buffer_count {
                let _ = surface.wait_for_frame_latency(200).expect("pre-wait");
                let seq = surface.damage_tracker().present_seq();
                let f = surface.acquire_next_frame().into_frame().expect("warmup");
                surface.present(f, full_params(1)).expect("warmup present");
                if surface.damage_tracker().present_seq() == seq {
                    assert!(!surface.damage_tracker().uncommitted_dirty().is_empty());
                    active = false;
                    break;
                }
            }
            if active {
                assert!(surface.damage_tracker().is_fully_warmed());
                let d1 = [RectU32::new(8, 8, 16, 16)];
                let probe = surface.acquire_next_frame().into_frame().expect("probe");
                assert_eq!(
                    surface.plan_frame_present(&probe, &d1, 1),
                    PresentPlan::FullFrame
                );
                let seq = surface.damage_tracker().present_seq();
                surface
                    .present_with_damage(probe, &d1, &[], 1)
                    .expect("post-warmup present");
                active = surface.damage_tracker().present_seq() > seq;
            }
            for i in 1..resized.buffer_count {
                if !active {
                    break;
                }
                let d = [RectU32::new(8 + i * 2, 8, 16, 16)];
                let f = surface.acquire_next_frame().into_frame().expect("acquire");
                let r_cur = match surface.plan_frame_present(&f, &d, 1) {
                    PresentPlan::FullFrame => Vec::new(),
                    PresentPlan::Partial { dirty_rects } => dirty_rects,
                    PresentPlan::SkipEmpty => unreachable!("non-empty rect cannot skip"),
                };
                let seq = surface.damage_tracker().present_seq();
                surface
                    .present_with_damage(f, &d, &r_cur, 1)
                    .expect("ring fill present");
                active = surface.damage_tracker().present_seq() > seq;
            }
            if active {
                let f_partial = surface.acquire_next_frame().into_frame().expect("partial");
                let d_final = [RectU32::new(32, 32, 12, 12)];
                match surface.plan_frame_present(&f_partial, &d_final, 1) {
                    PresentPlan::Partial { dirty_rects } => {
                        assert!(!dirty_rects.is_empty());
                        surface
                            .present_with_damage(f_partial, &d_final, &dirty_rects, 1)
                            .expect("partial present_with_damage");
                    }
                    other => panic!("expected PresentPlan::Partial, got {other:?}"),
                }
            }
        }

        drop(surface);
        assert_eq!(dev.live_resource_counts(), LiveResourceCounts::ZERO);
    }
}
