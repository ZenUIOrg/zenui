//! 宿主自管 DirectComposition 视觉树、512px 分桶交换链、4×4 纯色防闪烁底衬与两阶段 240Hz 原生标题栏缩放引擎。
//!
//! 核心架构（不以无边框自绘逃避原生 `WS_OVERLAPPEDWINDOW` 标题栏）：
//! 1. **自管 DComp 视觉树**：每窗口由宿主直接持有 `IDCompositionDevice` + `IDCompositionTarget(topmost=false)`
//!    + `root_visual` -> `[bottom] backdrop_visual (4×4 wgpu::Surface 缩放 4096×4096)` +
//!      `[top] content_visual (主交换链 1:1 物理像素 + 可复用 IDCompositionRectangleClip + NEAREST_NEIGHBOR/HARD)`；
//! 2. **零 `ResizeBuffers` 拖拽缩放**：进入 `WM_ENTERSIZEMOVE` 后主交换链按 512px 桶向上增长，
//!    99% 拖拽步完全不触发 `surface.configure` 的设备全排空与 `ResizeBuffers`，退出缩放时收缩回精确客户区尺寸；
//! 3. **两阶段原生标题栏同步**：
//!    - Phase 1（`WM_NCCALCSIZE`、`DefWindowProcW` 之后）：按 OS 算出的精确新客户区预渲染到分桶交换链，
//!      提交 GPU 命令并以可复用 `ID3D12Fence` 有界等待（≤ 2ms）像素在 VRAM 就绪后暂存 `StagedResizeFrame`；
//!    - Phase 2（`WM_WINDOWPOSCHANGED`、`DefWindowProcW` 之前）：在 `win32k` 刚原子提交原生标题栏与窗口外框后的
//!      20–50µs 内直接 `Present(0, 0)` + `SetClip` + `Commit()`，实现 0px 标题栏与客户区宽度对齐。

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
use windows::Win32::Graphics::DirectComposition::{
    DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, DCOMPOSITION_BORDER_MODE_HARD,
    DCompositionCreateDevice2, IDCompositionDevice, IDCompositionRectangleClip,
    IDCompositionScaleTransform, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows_core::{IUnknown, Interface as _};
use zenui_presentation::PresentationSnapshot;
use zenui_render::{Scene, wgpu};

use crate::host::accessibility::commit_scene;
use crate::host::gpu::{
    LossPhase, PendingScene, pending_row_windows, request_repaint, schedule_motion_frame,
    target_config,
};
use crate::host::{Host, HostError, WindowHost, client_size};

/// 实时拖拽缩放期间主交换链的分配步长桶（物理像素）。
const SWAPCHAIN_BUCKET_PX: u32 = 512;
/// 每次跨桶扩容时额外预留的拖拽余量（物理像素），避免紧贴桶边界反复重配。
const SWAPCHAIN_GROW_HEADROOM_PX: u32 = 256;
/// `WM_NCCALCSIZE` 预渲染后的有界 D3D12 Fence 等待上限（毫秒）。
const RESIZE_FENCE_TIMEOUT_MS: u32 = 2;
/// 4×4 纯色底衬的放大倍率（`4 * 4096 = 16384` 物理像素，覆盖 16K 桌面且由 DWM 自动裁剪至 `rcClient`）。
const BACKDROP_SCALE_FACTOR: f32 = 4096.0;

/// 将拖拽目标维度加上余量后向上取整至 512px 步长桶，同时不超过设备 2D 纹理上限。
pub(in crate::host) fn bucket_512(dim: u32, max_dim: u32) -> u32 {
    let min_dim = dim.max(1);
    let cap = max_dim.max(min_dim);
    let padded = min_dim.saturating_add(SWAPCHAIN_GROW_HEADROOM_PX);
    let rounded = padded
        .checked_next_multiple_of(SWAPCHAIN_BUCKET_PX)
        .unwrap_or(cap);
    rounded.min(cap).max(min_dim)
}

/// 宿主自管的单窗口 DirectComposition 视觉树。
///
/// 析构顺序安全不变量：必须在 `surface` 与 `backdrop_surface` 之后释放，
/// 且必须在 `NativeWindow`（`DestroyWindow(hwnd)`）之前释放；设备丢失重建时
/// 同样必须先释放旧的 `DCompWindowState`（销毁旧 `IDCompositionTarget`），
/// 再为同一 `HWND` 创建新目标，避免 `DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED`。
pub(in crate::host) struct DCompWindowState {
    device: IDCompositionDevice,
    _target: IDCompositionTarget,
    _root_visual: IDCompositionVisual,
    backdrop_visual: IDCompositionVisual,
    _backdrop_scale: IDCompositionScaleTransform,
    content_visual: IDCompositionVisual,
    content_clip: IDCompositionRectangleClip,
    clipped_size: (u32, u32),
}

impl DCompWindowState {
    /// 为指定 `HWND` 初始化 `root -> [backdrop, content]` DirectComposition 视觉树（尚未提交）。
    ///
    /// 调用方须在绑定并配置 `backdrop_surface` 与主 `surface` 后显式调用 [`Self::commit`]。
    pub(in crate::host) fn new(hwnd: HWND, init_w: u32, init_h: u32) -> Result<Self, HostError> {
        let w = init_w.max(1);
        let h = init_h.max(1);
        // 安全：传入 `None` 以创建无 D3D11 设备依赖的 DComp 设备（兼容 DX12 交换链视觉）。
        let device: IDCompositionDevice = unsafe { DCompositionCreateDevice2(None::<&IUnknown>) }
            .map_err(|error| {
                HostError::Surface(format!("DCompositionCreateDevice2 failed: {error}"))
            })?;
        // 安全：`hwnd` 由 `NativeWindow` 持有且存活覆盖 `DCompWindowState` 整个生命周期；
        // `topmost = false` 使视觉位于 GDI 重定向位图之上且严格位于原生非客户区标题栏与 HMENU 之下。
        let target = unsafe { device.CreateTargetForHwnd(hwnd, false) }.map_err(|error| {
            HostError::Surface(format!("CreateTargetForHwnd failed: {error}"))
        })?;
        // 安全：`device` 为有效 COM 对象，创建三个视觉节点。
        let root_visual = unsafe { device.CreateVisual() }
            .map_err(|error| HostError::Surface(format!("CreateVisual(root) failed: {error}")))?;
        // 安全：`device` 为有效 COM 对象。
        let backdrop_visual = unsafe { device.CreateVisual() }.map_err(|error| {
            HostError::Surface(format!("CreateVisual(backdrop) failed: {error}"))
        })?;
        // 安全：`device` 为有效 COM 对象。
        let content_visual = unsafe { device.CreateVisual() }.map_err(|error| {
            HostError::Surface(format!("CreateVisual(content) failed: {error}"))
        })?;

        // 安全：`device` 为有效 COM 对象；为 4×4 底衬视觉配置 4096×4096 最近邻硬边缩放。
        let backdrop_scale = unsafe { device.CreateScaleTransform() }.map_err(|error| {
            HostError::Surface(format!("CreateScaleTransform failed: {error}"))
        })?;
        // 安全：`backdrop_scale` 为刚创建的有效 COM 对象。
        unsafe {
            backdrop_scale
                .SetScaleX2(BACKDROP_SCALE_FACTOR)
                .and_then(|()| backdrop_scale.SetScaleY2(BACKDROP_SCALE_FACTOR))
                .and_then(|()| backdrop_visual.SetTransform(&backdrop_scale))
                .and_then(|()| {
                    backdrop_visual.SetBitmapInterpolationMode(
                        DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    )
                })
                .and_then(|()| backdrop_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_HARD))
        }
        .map_err(|error| HostError::Surface(format!("backdrop visual setup failed: {error}")))?;

        // 安全：`device` 为有效 COM 对象；为主内容视觉配置 1:1 精确物理像素裁剪矩形与最近邻硬边采样。
        let content_clip = unsafe { device.CreateRectangleClip() }.map_err(|error| {
            HostError::Surface(format!("CreateRectangleClip failed: {error}"))
        })?;
        // 安全：`content_clip` 与 `content_visual` 为有效 COM 对象。
        unsafe {
            content_clip
                .SetLeft2(0.0)
                .and_then(|()| content_clip.SetTop2(0.0))
                .and_then(|()| content_clip.SetRight2(w as f32))
                .and_then(|()| content_clip.SetBottom2(h as f32))
                .and_then(|()| content_visual.SetClip(&content_clip))
                .and_then(|()| {
                    content_visual.SetBitmapInterpolationMode(
                        DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    )
                })
                .and_then(|()| content_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_HARD))
        }
        .map_err(|error| HostError::Surface(format!("content visual setup failed: {error}")))?;

        // 安全：按底衬在下、主内容在上的顺序挂接视觉树并设为窗口目标根。
        unsafe {
            root_visual
                .AddVisual(&backdrop_visual, false, None::<&IDCompositionVisual>)
                .and_then(|()| root_visual.AddVisual(&content_visual, true, &backdrop_visual))
                .and_then(|()| target.SetRoot(&root_visual))
        }
        .map_err(|error| HostError::Surface(format!("DComp visual tree attach failed: {error}")))?;

        Ok(Self {
            device,
            _target: target,
            _root_visual: root_visual,
            backdrop_visual,
            _backdrop_scale: backdrop_scale,
            content_visual,
            content_clip,
            clipped_size: (w, h),
        })
    }

    /// 供 `wgpu::SurfaceTargetUnsafe::CompositionVisual` 使用的主内容视觉原始 COM 指针。
    pub(in crate::host) fn content_visual_raw(&self) -> *mut c_void {
        self.content_visual.as_raw()
    }

    /// 供 4×4 底衬 `wgpu::Surface` 使用的底衬视觉原始 COM 指针。
    pub(in crate::host) fn backdrop_visual_raw(&self) -> *mut c_void {
        self.backdrop_visual.as_raw()
    }

    /// 当前已提交给 DComp 的主内容物理像素裁剪尺寸。
    #[cfg(test)]
    pub(in crate::host) const fn clipped_size(&self) -> (u32, u32) {
        self.clipped_size
    }

    /// 提交当前挂起的 DComp 视觉树变更（`SetContent` / `SetClip` 不会自动提交）。
    pub(in crate::host) fn commit(&self) -> Result<(), HostError> {
        // 安全：`self.device` 为本结构持有的有效 COM 对象。
        unsafe { self.device.Commit() }
            .map_err(|error| HostError::Surface(format!("IDCompositionDevice::Commit failed: {error}")))
    }

    /// 更新主内容视觉的物理像素裁剪矩形并在尺寸变化时立即提交。
    pub(in crate::host) fn update_clip_and_commit(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(), HostError> {
        let w = width.max(1);
        let h = height.max(1);
        if self.clipped_size == (w, h) {
            return Ok(());
        }
        // 安全：`content_clip` 与 `device` 为本结构持有的有效 COM 对象。
        unsafe {
            self.content_clip
                .SetRight2(w as f32)
                .and_then(|()| self.content_clip.SetBottom2(h as f32))
                .and_then(|()| self.device.Commit())
        }
        .map_err(|error| {
            HostError::Surface(format!("DComp clip update/commit failed: {error}"))
        })?;
        self.clipped_size = (w, h);
        Ok(())
    }
}

/// 绑定到当前 DX12 `Device` 的可复用缩放完成围栏与 Win32 自动复位事件。
///
/// 消除每次 `WM_NCCALCSIZE` 有界等待新建内核事件句柄的开销；设备丢失重建时随旧 `Device`
/// 一并释放并在新 `Device` 上重建。
pub(in crate::host) struct ResizeSyncFence {
    fence: ID3D12Fence,
    event: HANDLE,
    next_value: u64,
}

impl ResizeSyncFence {
    /// 从当前 wgpu DX12 设备创建可复用 `ID3D12Fence` 与自动复位事件；非 DX12 后端返回 `None`。
    pub(in crate::host) fn new(device: &wgpu::Device) -> Option<Self> {
        // 安全：仅在本次闭包内只读借用底层 DX12 设备接口调用 `CreateFence`，不延长借用生命周期。
        let fence: ID3D12Fence = unsafe {
            let hal_device = device.as_hal::<wgpu::hal::api::Dx12>()?;
            hal_device
                .raw_device()
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .ok()?
        };
        // 安全：创建无名自动复位内核事件，由 `Drop` 负责 `CloseHandle`。
        let event = unsafe { CreateEventW(None, false, false, windows_core::PCWSTR::null()) }.ok()?;
        Some(Self {
            fence,
            event,
            next_value: 0,
        })
    }

    /// 在 `queue.submit` 返回之后向底层 `ID3D12CommandQueue` 追加 `Signal`，并最多等待 `timeout_ms` 毫秒。
    ///
    /// - 必须在 `wgpu::Queue::submit` 之后直接对 `ID3D12CommandQueue` 发信号（不可用 `add_signal_fence`），
    ///   防止 `wgpu-core` 内部先冲刷 `pending_writes` 导致信号提前触发；
    /// - 循环核对 `GetCompletedValue() >= target` 并在设置完成事件前复位 `event`，
    ///   杜绝上一帧超时后的迟到信号造成虚假早退。
    pub(in crate::host) fn signal_and_wait(&mut self, queue: &wgpu::Queue, timeout_ms: u32) {
        if timeout_ms == 0 {
            return;
        }
        self.next_value = self.next_value.wrapping_add(1).max(1);
        let target = self.next_value;
        // 安全：仅在当前调用帧短暂借用 DX12 命令队列并发出 FIFO 围栏信号；`self.fence` 同属当前设备。
        let signaled = unsafe {
            queue
                .as_hal::<wgpu::hal::api::Dx12>()
                .is_some_and(|hal_queue| hal_queue.as_raw().Signal(&self.fence, target).is_ok())
        };
        if !signaled {
            return;
        }
        // 安全：`self.fence` 与 `self.event` 均在本结构生命周期内有效。
        unsafe {
            if self.fence.GetCompletedValue() >= target {
                return;
            }
            let _ = ResetEvent(self.event);
            if self.fence.SetEventOnCompletion(target, self.event).is_err() {
                return;
            }
            let deadline = Instant::now() + Duration::from_millis(u64::from(timeout_ms));
            while self.fence.GetCompletedValue() < target {
                let remaining = deadline.saturating_duration_since(Instant::now());
                let remain_ms = remaining
                    .as_millis()
                    .min(u128::from(timeout_ms)) as u32;
                if remain_ms == 0 {
                    break;
                }
                let _ = WaitForSingleObject(self.event, remain_ms);
            }
        }
    }
}

impl Drop for ResizeSyncFence {
    fn drop(&mut self) {
        // 安全：`self.event` 由 `CreateEventW` 创建且唯一归本结构所有，仅在此处关闭一次。
        unsafe {
            let _ = CloseHandle(self.event);
        }
    }
}

/// Phase 1（`WM_NCCALCSIZE`）已渲染完成并提交 GPU 的待呈现帧，等待 Phase 2（`WM_WINDOWPOSCHANGED`）提交。
///
/// 若 `WM_WINDOWPOSCHANGED` 未到达或尺寸被系统钩子改写，直接丢弃本结构即安全释放已获取的后备缓冲。
pub(in crate::host) struct StagedResizeFrame {
    pub(super) frame: wgpu::SurfaceTexture,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) dpi: u32,
    pub(super) scene: Scene,
    pub(super) snapshot: PresentationSnapshot,
    pub(super) submitted_full_frame: Option<bool>,
}

/// 从宿主自管的 `IDCompositionVisual` 创建 `wgpu::Surface`。
///
/// # Safety
///
/// `visual_raw` 必须指向有效的 `IDCompositionVisual` COM 对象；`wgpu-hal` 会递增其引用计数，
/// 且调用方保证 `Surface` 先于对应的 `DCompWindowState` 与 `HWND` 释放。
pub(in crate::host) unsafe fn create_visual_surface(
    instance: &wgpu::Instance,
    visual_raw: *mut c_void,
) -> Result<wgpu::Surface<'static>, HostError> {
    // 安全：由调用方保证 `visual_raw` 有效且满足字段声明的释放顺序约束。
    unsafe {
        instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CompositionVisual(visual_raw))
    }
    .map_err(|error| HostError::Surface(error.to_string()))
}

/// 为 4×4 纯色防闪烁底衬表面构造交换链配置（2 缓冲、Opaque、`RENDER_ATTACHMENT`）。
pub(in crate::host) fn backdrop_surface_configuration(
    adapter: &wgpu::Adapter,
    surface: &wgpu::Surface<'_>,
) -> Result<wgpu::SurfaceConfiguration, HostError> {
    let capabilities = surface.get_capabilities(adapter);
    if !capabilities
        .formats
        .contains(&wgpu::TextureFormat::Bgra8Unorm)
    {
        return Err(HostError::Surface(String::from(
            "the DX12 backdrop surface offers no non-sRGB BGRA format",
        )));
    }
    let mut config = surface
        .get_default_config(adapter, 4, 4)
        .ok_or_else(|| HostError::Surface(String::from("the backdrop surface has no default config")))?;
    config.format = wgpu::TextureFormat::Bgra8Unorm;
    config.present_mode = if capabilities
        .present_modes
        .contains(&wgpu::PresentMode::Mailbox)
    {
        wgpu::PresentMode::Mailbox
    } else {
        wgpu::PresentMode::Fifo
    };
    config.desired_maximum_frame_latency = 1;
    if capabilities
        .alpha_modes
        .contains(&wgpu::CompositeAlphaMode::Opaque)
    {
        config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
    }
    config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
    Ok(config)
}

/// 同步窗口的 4×4 纯色防闪烁底衬颜色；颜色未变时零 GPU/CPU 开销。
pub(in crate::host) fn sync_backdrop_surface(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    window: &mut WindowHost,
    bg_rgba: [u8; 4],
) {
    if window.backdrop_color == Some(bg_rgba) {
        return;
    }
    let Some(surface) = window.backdrop_surface.as_ref() else {
        return;
    };
    let mut reconfigured = false;
    let frame = loop {
        match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame)
            | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => break frame,
            wgpu::CurrentSurfaceTexture::Outdated if !reconfigured => {
                surface.configure(device, &window.backdrop_config);
                if let Some(dcomp) = window.dcomp.as_ref() {
                    let _ = dcomp.commit();
                }
                reconfigured = true;
            }
            _ => return,
        }
    };
    let view = frame.texture.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("zenui dcomp backdrop clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: f64::from(bg_rgba[0]) / 255.0,
                        g: f64::from(bg_rgba[1]) / 255.0,
                        b: f64::from(bg_rgba[2]) / 255.0,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }
    queue.submit([encoder.finish()]);
    queue.present(frame);
    window.backdrop_color = Some(bg_rgba);
}

impl Host {
    /// Phase 1（`WM_NCCALCSIZE`）：在 `win32k` 提交新窗口外框前，按 OS 算出的精确新客户区尺寸
    /// 预先渲染并有界等待 GPU 像素落地，将结果暂存到 `window.staged_resize_frame`。
    pub(in crate::host) fn pre_render_resize(&mut self, hwnd: HWND, new_w: u32, new_h: u32) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let result = self.with_window(key, |host, window| {
            window.staged_resize_frame = None;
            if new_w == 0
                || new_h == 0
                || !window.native.shown
                || host.adapter_is_warp
                || window.close_requested
                || !host.runtime.window_visible(window.ctx)
            {
                return Ok(());
            }
            if host.latched_loss.is_some()
                || host.loss_phase != LossPhase::Clear
                || host.loss.is_lost()
            {
                return Ok(());
            }
            // 安全：`hwnd` 由窗口条目持有。
            let dpi = unsafe { GetDpiForWindow(window.hwnd()) };
            let rev = host
                .runtime
                .presentation_revision_of(window.ctx)
                .unwrap_or(window.snapshot_revision);
            let rev_matches = window.last_snapshot.is_some() && window.snapshot_revision == rev;
            if window.last_presented_geom == Some((new_w, new_h, dpi))
                && !window.paint_requested
                && rev_matches
            {
                return Ok(());
            }
            host.stage_resize_frame(window, new_w, new_h, dpi)
        });
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
    }

    fn stage_resize_frame(
        &mut self,
        window: &mut WindowHost,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<(), HostError> {
        let rev = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        let (mut snapshot, delta, snapshot_changed) =
            if let Some(cached) = window.last_snapshot.as_ref()
                && window.snapshot_revision == rev
            {
                (cached.clone(), None, false)
            } else {
                match self.runtime.presentation_update_of(window.ctx) {
                    Ok(update) => {
                        let d = update.delta().cloned();
                        let snap = update.into_snapshot();
                        let changed = window.last_snapshot.as_ref() != Some(&snap);
                        (snap, d, changed)
                    }
                    Err(zenui_runtime::WindowError::Hidden) => return Ok(()),
                    Err(error) => return Err(HostError::Snapshot(error)),
                }
            };

        window.defer_row_window_sync = false;
        self.ensure_surface_for_size(window, width, height)?;

        let dark_bar = snapshot.appearance() == zenui_presentation::Appearance::Dark;
        if window.last_dark_title_bar != Some(dark_bar) {
            crate::host::preferences::apply_window_dark_title_bar(window.hwnd(), dark_bar);
            window.last_dark_title_bar = Some(dark_bar);
        }

        let scene = self.build_scene_with_reveal(
            window,
            &snapshot,
            delta.as_ref(),
            width,
            height,
            snapshot_changed,
        )?;
        let row_windows = pending_row_windows(&scene);
        let scene =
            self.apply_row_windows(window, &mut snapshot, PendingScene { scene, row_windows })?;

        sync_backdrop_surface(
            &self.device,
            &self.queue,
            window,
            scene.palette().background,
        );

        let _stats = window.paint.prepare(&scene);
        let target = target_config(self.format, width, height)?;
        if self.renderer_target != target {
            self.renderer.resize(target);
            self.renderer_target = target;
        }

        let mut reconfigured = false;
        let frame = loop {
            match self.next_surface_status(window)? {
                wgpu::CurrentSurfaceTexture::Success(frame)
                | wgpu::CurrentSurfaceTexture::Suboptimal(frame) => break frame,
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    return Ok(());
                }
                wgpu::CurrentSurfaceTexture::Outdated if !reconfigured => {
                    window.persistent_target.invalidate();
                    self.current_surface(window)?
                        .configure(&self.device, &window.surface_config);
                    if let Some(dcomp) = window.dcomp.as_ref() {
                        let _ = dcomp.commit();
                    }
                    reconfigured = true;
                }
                wgpu::CurrentSurfaceTexture::Outdated => return Ok(()),
                wgpu::CurrentSurfaceTexture::Lost => {
                    window.persistent_target.invalidate();
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(());
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    window.persistent_target.invalidate();
                    window.paint_requested = true;
                    self.validation_status()?;
                    return Ok(());
                }
            }
        };

        let mut encoder = self.device.create_command_encoder(&Default::default());
        let swap_exact =
            window.surface_config.width == width && window.surface_config.height == height;
        let use_persistent = swap_exact
            && !window.in_size_move
            && window
                .surface_config
                .usage
                .contains(wgpu::TextureUsages::COPY_DST);
        let submitted_full_frame = if use_persistent {
            let render_stats = match self.renderer.render_prepared_persistent(
                &scene,
                &mut window.paint,
                &mut window.persistent_target,
                &mut encoder,
            ) {
                Ok(s) => s,
                Err(error) => {
                    window.persistent_target.invalidate();
                    if reconfigured {
                        return Err(HostError::Render(error));
                    }
                    self.surface_lost()?;
                    return Ok(());
                }
            };
            if let Some(persistent_tex) = window.persistent_target.texture() {
                encoder.copy_texture_to_texture(
                    persistent_tex.as_image_copy(),
                    frame.texture.as_image_copy(),
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
            }
            Some(!render_stats.partial_encode())
        } else {
            window.persistent_target.invalidate();
            let view = frame.texture.create_view(&Default::default());
            if let Err(error) =
                self.renderer
                    .render_prepared(&scene, &mut window.paint, &view, &mut encoder)
            {
                if reconfigured {
                    return Err(HostError::Render(error));
                }
                self.surface_lost()?;
                return Ok(());
            }
            None
        };

        self.queue.submit([encoder.finish()]);
        if let Some(fence) = self.resize_fence.as_mut() {
            fence.signal_and_wait(&self.queue, RESIZE_FENCE_TIMEOUT_MS);
        }
        window.staged_resize_frame = Some(StagedResizeFrame {
            frame,
            width,
            height,
            dpi,
            scene,
            snapshot,
            submitted_full_frame,
        });
        Ok(())
    }

    /// Phase 2（`WM_WINDOWPOSCHANGED`、`DefWindowProcW` 之前）：
    /// 立即呈现 Phase 1 已在 VRAM 就绪的后备缓冲并原子提交新裁剪矩形，紧随原生标题栏完成同帧合图。
    pub(in crate::host) fn commit_staged_resize(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        let has_staged = self
            .windows
            .get(key)
            .is_some_and(|w| w.staged_resize_frame.is_some());
        if !has_staged {
            return;
        }
        let result = self.with_window(key, |host, window| {
            let Some(staged) = window.staged_resize_frame.take() else {
                return Ok(());
            };
            let (actual_w, actual_h) = client_size(window.hwnd())?;
            if actual_w == 0
                || actual_h == 0
                || actual_w != staged.width
                || actual_h != staged.height
            {
                // 系统或钩子修改了最终客户区尺寸：丢弃暂存帧释放后备缓冲，由随后的 `WM_SIZE` 兜底渲染。
                return Ok(());
            }
            // 安全：`hwnd` 由窗口条目持有。
            let actual_dpi = unsafe { GetDpiForWindow(window.hwnd()) };
            if actual_dpi != staged.dpi {
                return Ok(());
            }

            host.queue.present(staged.frame);
            if let Some(dcomp) = window.dcomp.as_mut() {
                dcomp.update_clip_and_commit(staged.width, staged.height)?;
            }
            #[cfg(test)]
            {
                host.counters.presents += 1;
                host.counters.two_phase_commits += 1;
            }
            host.presented_since_rebuild = true;
            if host.loss_phase == LossPhase::AwaitingPresent
                && host.loss.clear_if(host.loss_epoch)
            {
                host.loss_phase = LossPhase::Clear;
                host.loss_epoch = 0;
                host.recovery_attempts = 0;
                host.attempt_adapter = None;
            }
            if let Some(was_full) = staged.submitted_full_frame {
                window
                    .persistent_target
                    .commit_submitted(staged.scene.build_id(), was_full);
            }
            let facts_changed = commit_scene(host, window, &staged.snapshot, staged.scene);
            window.paint.commit();
            window.paint_region = false;
            // 安全：仅清除本窗口更新区域，避免冗余 `WM_PAINT`。
            unsafe {
                let _ = ValidateRect(Some(window.hwnd()), None);
            }
            window.preserve_press_on_next_rebuild = false;
            window.paint_requested = facts_changed;
            window.last_presented_geom = Some((staged.width, staged.height, actual_dpi));
            host.position_ime(window, &staged.snapshot);
            host.adopt_rendered_snapshot(window, staged.snapshot);
            if facts_changed {
                request_repaint(window);
            }
            schedule_motion_frame(host, window);
            Ok(())
        });
        if let Err(error) = result {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// `WM_SIZE` / `WM_DPICHANGED` 统一几何更新入口：若 Phase 2 刚在同一 `(w, h, dpi)` 与快照版本完成呈现，
    /// 直接去重跳过；否则走常规同步绘制并清除系统更新区域。
    pub(in crate::host) fn handle_wm_size(&mut self, hwnd: HWND) {
        self.note_window_geometry_changed(hwnd);
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        if let Some(window) = self.windows.get_mut(key) {
            window.staged_resize_frame = None;
            if let Ok((w, h)) = client_size(hwnd)
                && w > 0
                && h > 0
            {
                // 安全：`hwnd` 由窗口条目持有。
                let dpi = unsafe { GetDpiForWindow(hwnd) };
                let rev = self
                    .runtime
                    .presentation_revision_of(window.ctx)
                    .unwrap_or(window.snapshot_revision);
                let rev_matches =
                    window.last_snapshot.is_some() && window.snapshot_revision == rev;
                if window.last_presented_geom == Some((w, h, dpi))
                    && !window.paint_requested
                    && rev_matches
                {
                    return;
                }
            }
        }
        self.paint(hwnd);
        // 安全：帧已按当前尺寸呈现，清除同尺寸重复更新区域。
        unsafe {
            let _ = ValidateRect(Some(hwnd), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bucket_512;

    #[test]
    fn bucket_512_rounds_up_with_headroom_and_respects_max_dim() {
        assert_eq!(bucket_512(1, 16384), 512);
        assert_eq!(bucket_512(256, 16384), 512);
        assert_eq!(bucket_512(257, 16384), 1024);
        assert_eq!(bucket_512(1000, 16384), 1536);
        assert_eq!(bucket_512(1280, 16384), 1536);
        assert_eq!(bucket_512(1281, 16384), 2048);
        assert_eq!(bucket_512(16200, 16384), 16384);
        assert_eq!(bucket_512(0, 16384), 512);
    }
}
