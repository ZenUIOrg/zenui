//! 宿主自管 DirectComposition 视觉树、512px 分桶交换链、4×4 纯色防闪烁底衬与两阶段 240Hz 原生标题栏缩放引擎。
//!
//! 核心架构（不以无边框自绘逃避原生 `WS_OVERLAPPEDWINDOW` 标题栏）：
//! 1. **自管 DComp 视觉树**：每窗口由宿主直接持有 `IDCompositionDevice` + `IDCompositionTarget(topmost=false)`
//!    + `root_visual` -> `[bottom] backdrop_visual (4×4 Dx12Surface 按 4096 倍放大至 16384×16384)` +
//!      `[mid] content_visual (主交换链 1:1 物理像素 + 可复用 IDCompositionRectangleClip + NEAREST_NEIGHBOR/HARD)` +
//!      `[top] offload_root_visual (硬件离载动画根视觉)` +
//!      `[anchor] atlas_anchor_visual (0×0 裁剪共享图集锚点视觉，保证合成交换链恒绑定于活动目标)`；
//! 2. **零 `ResizeBuffers` 拖拽缩放**：进入 `WM_ENTERSIZEMOVE` 后主交换链按 512px 桶向上增长，
//!    99% 拖拽步完全不触发 `surface.configure` 的设备全排空与 `ResizeBuffers`，退出缩放时收缩回精确客户区尺寸；
//! 3. **两阶段原生标题栏同步**：
//!    - Phase 1（`WM_NCCALCSIZE`、`DefWindowProcW` 之后）：按 OS 算出的精确新客户区预渲染到分桶交换链，
//!      提交 GPU 命令并经 `Dx12Device::signal_and_wait_fence` 有界等待（≤ 2ms）像素在 VRAM 就绪后暂存 `StagedResizeFrame`；
//!    - Phase 2（`WM_WINDOWPOSCHANGED`、`DefWindowProcW` 之前）：在 `win32k` 刚原子提交原生标题栏与窗口外框后的
//!      20–50µs 内直接 `Present1(0, DO_NOT_WAIT)` + `SetClip` + `Commit()`，实现 0px 标题栏与客户区宽度对齐。

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::DirectComposition::{
    DCOMPOSITION_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, DCOMPOSITION_BORDER_MODE_HARD,
    DCOMPOSITION_FRAME_STATISTICS, DCompositionCreateDevice2, IDCompositionDevice,
    IDCompositionRectangleClip, IDCompositionScaleTransform, IDCompositionTarget,
    IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows_core::IUnknown;
use zenui_dx12::{Dx12Device, Dx12Surface, Dx12SurfaceFrame, PresentOutcome};
use zenui_gpu::{
    AcquireOutcome, ClearColor, CommandRecorder, GpuError, RenderDevice, RenderSurface,
    SurfaceConfig,
};
use zenui_presentation::PresentationSnapshot;
use zenui_render::Scene;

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

/// 将拖拽目标维度加上余量后向上取整至 512px 步长桶，同时不超过设备 2D 纹理上限与 `u16::MAX`。
pub(in crate::host) fn bucket_512(dim: u32, max_dim: u32) -> u32 {
    let min_dim = dim.max(1);
    let cap = max_dim.min(u32::from(u16::MAX)).max(min_dim);
    let padded = min_dim.saturating_add(SWAPCHAIN_GROW_HEADROOM_PX);
    let rounded = padded
        .checked_next_multiple_of(SWAPCHAIN_BUCKET_PX)
        .unwrap_or(cap);
    rounded.min(cap).max(min_dim)
}

/// 设备恢复重建多窗口时的临时承载结构，以字段声明顺序强制保证
/// `surface` 与 `backdrop_surface` 在错误展开路径上同样先于 `dcomp` 释放。
pub(in crate::host) struct StagedWindowPresentation {
    pub(in crate::host) surface: Dx12Surface,
    pub(in crate::host) backdrop_surface: Dx12Surface,
    pub(in crate::host) dcomp: DCompWindowState,
    pub(in crate::host) backdrop_config: SurfaceConfig,
    pub(in crate::host) surface_config: SurfaceConfig,
    pub(in crate::host) key: &'static str,
}

/// 宿主自管的单窗口 DirectComposition 视觉树。
///
/// 析构顺序安全不变量：必须在 `surface` 与 `backdrop_surface` 之后释放，
/// 且必须在 `NativeWindow`（`DestroyWindow(hwnd)`）之前释放；设备丢失重建时
/// 同样必须先释放旧的 `DCompWindowState`（销毁旧 `IDCompositionTarget`），
/// 再为同一 `HWND` 创建新目标，避免 `DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED`。
/// 内部字段将 `device` 置于末尾，使子视觉与目标对象按声明顺序先于设备释放。
pub(in crate::host) struct DCompWindowState {
    _atlas_anchor_clip: IDCompositionRectangleClip,
    atlas_anchor_visual: IDCompositionVisual,
    offload_root_clip: IDCompositionRectangleClip,
    offload_root_visual: IDCompositionVisual,
    content_clip: IDCompositionRectangleClip,
    content_visual: IDCompositionVisual,
    _backdrop_scale: IDCompositionScaleTransform,
    backdrop_visual: IDCompositionVisual,
    _root_visual: IDCompositionVisual,
    _target: IDCompositionTarget,
    device: IDCompositionDevice,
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
        let target = unsafe { device.CreateTargetForHwnd(hwnd, false) }
            .map_err(|error| HostError::Surface(format!("CreateTargetForHwnd failed: {error}")))?;
        // 安全：`device` 为有效 COM 对象，创建五个视觉节点。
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
        // SAFETY: `device` 为有效 COM 对象，创建位于主内容之上的硬件离载动画根视觉与 0×0 图集锚点视觉。
        let offload_root_visual = unsafe { device.CreateVisual() }.map_err(|error| {
            HostError::Surface(format!("CreateVisual(offload_root) failed: {error}"))
        })?;
        // SAFETY: `device` 为有效 COM 对象。
        let atlas_anchor_visual = unsafe { device.CreateVisual() }.map_err(|error| {
            HostError::Surface(format!("CreateVisual(atlas_anchor) failed: {error}"))
        })?;
        // SAFETY: `device` 为有效 COM 对象；0×0 裁剪确保锚点视觉不绘制任何像素，仅向 DWM/WARP 声明图集交换链已挂树。
        let atlas_anchor_clip = unsafe { device.CreateRectangleClip() }.map_err(|error| {
            HostError::Surface(format!("CreateRectangleClip(atlas_anchor) failed: {error}"))
        })?;
        // SAFETY: `atlas_anchor_clip` 与 `atlas_anchor_visual` 均为有效 COM 对象。
        unsafe {
            atlas_anchor_clip
                .SetLeft2(0.0)
                .and_then(|()| atlas_anchor_clip.SetTop2(0.0))
                .and_then(|()| atlas_anchor_clip.SetRight2(0.0))
                .and_then(|()| atlas_anchor_clip.SetBottom2(0.0))
                .and_then(|()| atlas_anchor_visual.SetClip(&atlas_anchor_clip))
        }
        .map_err(|error| {
            HostError::Surface(format!("atlas anchor visual setup failed: {error}"))
        })?;

        // 安全：`device` 为有效 COM 对象；为 4×4 底衬视觉配置 4096 倍最近邻硬边缩放（覆盖 16384×16384 物理像素）。
        let backdrop_scale = unsafe { device.CreateScaleTransform() }
            .map_err(|error| HostError::Surface(format!("CreateScaleTransform failed: {error}")))?;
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
        let content_clip = unsafe { device.CreateRectangleClip() }
            .map_err(|error| HostError::Surface(format!("CreateRectangleClip failed: {error}")))?;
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

        // 安全：`device` 为有效 COM 对象；为离载动画根视觉配置与客户区一致的物理像素裁剪矩形。
        let offload_root_clip = unsafe { device.CreateRectangleClip() }.map_err(|error| {
            HostError::Surface(format!("CreateRectangleClip(offload) failed: {error}"))
        })?;
        // 安全：`offload_root_clip` 与 `offload_root_visual` 为有效 COM 对象。
        unsafe {
            offload_root_clip
                .SetLeft2(0.0)
                .and_then(|()| offload_root_clip.SetTop2(0.0))
                .and_then(|()| offload_root_clip.SetRight2(w as f32))
                .and_then(|()| offload_root_clip.SetBottom2(h as f32))
                .and_then(|()| offload_root_visual.SetClip(&offload_root_clip))
        }
        .map_err(|error| {
            HostError::Surface(format!("offload root visual setup failed: {error}"))
        })?;

        // SAFETY: 按底衬在下、主内容居中、硬件离载层在上、0×0 图集锚点独立挂于 `root_visual` 的顺序挂接视觉树并设为窗口目标根。
        unsafe {
            root_visual
                .AddVisual(&backdrop_visual, false, None::<&IDCompositionVisual>)
                .and_then(|()| root_visual.AddVisual(&content_visual, true, &backdrop_visual))
                .and_then(|()| root_visual.AddVisual(&offload_root_visual, true, &content_visual))
                .and_then(|()| {
                    root_visual.AddVisual(&atlas_anchor_visual, true, &offload_root_visual)
                })
                .and_then(|()| target.SetRoot(&root_visual))
        }
        .map_err(|error| HostError::Surface(format!("DComp visual tree attach failed: {error}")))?;

        Ok(Self {
            _atlas_anchor_clip: atlas_anchor_clip,
            atlas_anchor_visual,
            offload_root_clip,
            offload_root_visual,
            content_clip,
            content_visual,
            _backdrop_scale: backdrop_scale,
            backdrop_visual,
            _root_visual: root_visual,
            _target: target,
            device,
            clipped_size: (w, h),
        })
    }

    /// 窗口持有的 `IDCompositionDevice` COM 对象（供离载图层创建视觉、裁剪、变换与动画）。
    pub(in crate::host) fn device(&self) -> &IDCompositionDevice {
        &self.device
    }

    /// 位于主内容视觉之上、裁剪到精确客户区的硬件离载根视觉。
    pub(in crate::host) fn offload_root_visual(&self) -> &IDCompositionVisual {
        &self.offload_root_visual
    }

    /// 查询 DWM 合成器帧统计信息（提供与 `SetAbsoluteBeginTime` 同源的 QPC 下一帧时间戳）。
    pub(in crate::host) fn frame_statistics(&self) -> Option<DCOMPOSITION_FRAME_STATISTICS> {
        // SAFETY: `self.device` 为本结构持有的有效 COM 对象。
        unsafe { self.device.GetFrameStatistics() }.ok()
    }

    /// 将主内容 `IDXGISwapChain3` 绑定（或解绑）至 `content_visual`；调用方须随后执行 `commit()`。
    pub(in crate::host) fn set_content_swap_chain(
        &self,
        swap_chain: Option<&IDXGISwapChain3>,
    ) -> Result<(), HostError> {
        // SAFETY: `content_visual` 与可选 `IDXGISwapChain3` 均在当前调用期有效且位于 UI 线程。
        unsafe {
            match swap_chain {
                Some(sc) => self.content_visual.SetContent(sc),
                None => self.content_visual.SetContent(None::<&IUnknown>),
            }
        }
        .map_err(|error| HostError::Surface(format!("content_visual.SetContent failed: {error}")))
    }

    /// 将 4×4 防闪烁底衬 `IDXGISwapChain3` 绑定（或解绑）至 `backdrop_visual`。
    pub(in crate::host) fn set_backdrop_swap_chain(
        &self,
        swap_chain: Option<&IDXGISwapChain3>,
    ) -> Result<(), HostError> {
        // SAFETY: `backdrop_visual` 与可选 `IDXGISwapChain3` 均在当前调用期有效且位于 UI 线程。
        unsafe {
            match swap_chain {
                Some(sc) => self.backdrop_visual.SetContent(sc),
                None => self.backdrop_visual.SetContent(None::<&IUnknown>),
            }
        }
        .map_err(|error| HostError::Surface(format!("backdrop_visual.SetContent failed: {error}")))
    }

    /// 将共享离载图集 `IDXGISwapChain3` 绑定（或解绑）至直挂于 `root_visual` 的 0×0 锚点视觉。
    pub(in crate::host) fn set_offload_atlas_anchor(
        &self,
        swap_chain: Option<&IDXGISwapChain3>,
    ) -> Result<(), HostError> {
        // SAFETY: `atlas_anchor_visual` 与可选 `IDXGISwapChain3` 均在当前调用期有效且位于 UI 线程。
        unsafe {
            match swap_chain {
                Some(sc) => self.atlas_anchor_visual.SetContent(sc),
                None => self.atlas_anchor_visual.SetContent(None::<&IUnknown>),
            }
        }
        .map_err(|error| {
            HostError::Surface(format!("atlas_anchor_visual.SetContent failed: {error}"))
        })
    }

    /// 当前已提交给 DComp 的主内容物理像素裁剪尺寸。
    #[cfg(test)]
    pub(in crate::host) const fn clipped_size(&self) -> (u32, u32) {
        self.clipped_size
    }

    /// 提交当前挂起的 DComp 视觉树变更（`SetContent` / `SetClip` 不会自动提交）。
    pub(in crate::host) fn commit(&self) -> Result<(), HostError> {
        // 安全：`self.device` 为本结构持有的有效 COM 对象。
        unsafe { self.device.Commit() }.map_err(|error| {
            HostError::Surface(format!("IDCompositionDevice::Commit failed: {error}"))
        })
    }

    /// 更新客户区裁剪并在尺寸变化或 `force_commit` 为真（如离载视觉树变更）时提交单次 `Commit`。
    pub(in crate::host) fn update_clip_and_commit_with_force(
        &mut self,
        width: u32,
        height: u32,
        force_commit: bool,
    ) -> Result<(), HostError> {
        let w = width.max(1);
        let h = height.max(1);
        let size_changed = self.clipped_size != (w, h);
        if !size_changed && !force_commit {
            return Ok(());
        }
        // 安全：`content_clip`、`offload_root_clip` 与 `device` 均为本结构持有的有效 COM 对象。
        let res = unsafe {
            let clip_res = if size_changed {
                self.content_clip
                    .SetRight2(w as f32)
                    .and_then(|()| self.content_clip.SetBottom2(h as f32))
                    .and_then(|()| self.offload_root_clip.SetRight2(w as f32))
                    .and_then(|()| self.offload_root_clip.SetBottom2(h as f32))
            } else {
                Ok(())
            };
            clip_res.and_then(|()| self.device.Commit())
        };
        res.map_err(|error| {
            HostError::Surface(format!("DComp clip update/commit failed: {error}"))
        })?;
        self.clipped_size = (w, h);
        Ok(())
    }
}

/// Phase 1（`WM_NCCALCSIZE`）已渲染完成并提交 GPU 的待呈现帧，等待 Phase 2（`WM_WINDOWPOSCHANGED`）提交。
///
/// 始终直写交换链并令 `PersistentTarget` 失效，因此若 `WM_WINDOWPOSCHANGED` 未到达或尺寸被系统钩子改写，
/// 直接丢弃本结构即可零副作用释放后备缓冲并恢复 `PRESENT` 状态，绝不污染持久渲染目标。
pub(in crate::host) struct StagedResizeFrame {
    pub(super) frame: Dx12SurfaceFrame,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) dpi: u32,
    pub(in crate::host) dcomp_force_commit: bool,
    pub(in crate::host) scene: Scene,
    pub(in crate::host) snapshot: PresentationSnapshot,
}

/// 为 4×4 纯色防闪烁底衬表面构造 2 缓冲 Opaque 配置。
pub(in crate::host) fn backdrop_surface_configuration() -> SurfaceConfig {
    SurfaceConfig {
        buffer_count: 2,
        ..SurfaceConfig::legacy_srgb8(4, 4)
    }
}

/// 创建窗口交换链时的结构化错误，保留 `DeviceLost` 与其他表面错误的区分以便触发恢复流程。
pub(in crate::host) enum SurfaceInitError {
    DeviceLost(String),
    Other(HostError),
}

impl SurfaceInitError {
    pub(in crate::host) fn into_host_error(self) -> HostError {
        match self {
            Self::DeviceLost(message) => HostError::Surface(message),
            Self::Other(err) => err,
        }
    }
}

fn map_surface_init_error(error: GpuError) -> SurfaceInitError {
    match error {
        GpuError::DeviceLost { message } => SurfaceInitError::DeviceLost(message),
        other => SurfaceInitError::Other(HostError::Surface(other.to_string())),
    }
}

/// 在给定 `DCompWindowState` 上创建并绑定 4×4 底衬与主内容原生 `Dx12Surface`，最后原子提交 `dcomp.commit()`。
///
/// 4×4 底衬始终使用 `FLIP_DISCARD`（Mailbox）；主内容表面仅在可见硬件窗口（`prefer_flip_sequential == true`）
/// 下创建 `FLIP_SEQUENTIAL` 以支持精确 `R_cur` 局部呈现，隐藏窗口与 WARP 适配器则采用 `FLIP_DISCARD`
/// 避免无合成器环境下的 FIFO 翻转队列饱和。
pub(in crate::host) fn create_window_surfaces(
    device: &Dx12Device,
    dcomp: &DCompWindowState,
    surface_config: SurfaceConfig,
    prefer_flip_sequential: bool,
) -> Result<(Dx12Surface, SurfaceConfig, Dx12Surface, SurfaceConfig), SurfaceInitError> {
    let backdrop_config = backdrop_surface_configuration();
    let backdrop_surface = Dx12Surface::create_for_composition_discard(device, backdrop_config)
        .map_err(map_surface_init_error)?;
    let create_main = |cfg: SurfaceConfig| {
        if prefer_flip_sequential {
            Dx12Surface::create_for_composition(device, cfg)
        } else {
            Dx12Surface::create_for_composition_discard(device, cfg)
        }
    };
    let (surface, actual_surface_config) = match create_main(surface_config) {
        Ok(surface) => (surface, surface_config),
        Err(GpuError::UnsupportedFeature { .. })
            if surface_config.color_space == zenui_gpu::ColorSpace::PqBt2020 =>
        {
            // 部分适配器或非 HDR 合成输出拒绝 `Rgb10a2Unorm` + `PqBt2020`：
            // 自动回退到 `Rgba16Float` + `LinearScRgb` 而不中断窗口创建。
            let fallback = SurfaceConfig {
                format: zenui_gpu::TextureFormat::Rgba16Float,
                color_space: zenui_gpu::ColorSpace::LinearScRgb,
                ..surface_config
            };
            let surface = create_main(fallback).map_err(map_surface_init_error)?;
            (surface, fallback)
        }
        Err(error) => return Err(map_surface_init_error(error)),
    };
    if let Err(err) = dcomp
        .set_backdrop_swap_chain(Some(backdrop_surface.raw_swap_chain()))
        .and_then(|()| dcomp.set_content_swap_chain(Some(surface.raw_swap_chain())))
        .and_then(|()| dcomp.commit())
    {
        let _ = dcomp.set_content_swap_chain(None);
        let _ = dcomp.set_backdrop_swap_chain(None);
        return Err(SurfaceInitError::Other(err));
    }
    Ok((
        backdrop_surface,
        backdrop_config,
        surface,
        actual_surface_config,
    ))
}

/// 同步窗口的 4×4 纯色防闪烁底衬颜色；颜色未变时零 GPU/CPU 开销。
///
/// 仅在 `Present1` 返回 `PresentOutcome::Presented` 后才锁存 `window.backdrop_color`；
/// 遭遇 `GpuError::DeviceLost` 时向上传递以便宿主转入设备丢失恢复。
pub(in crate::host) fn sync_backdrop_surface(
    device: &Dx12Device,
    window: &mut WindowHost,
    bg_rgba: [u8; 4],
) -> Result<(), GpuError> {
    if window.backdrop_color == Some(bg_rgba) {
        return Ok(());
    }
    let Some(surface) = window.backdrop_surface.as_mut() else {
        return Ok(());
    };
    let mut reconfigured = false;
    let frame = loop {
        match surface.acquire_next_frame() {
            AcquireOutcome::Ok(frame) | AcquireOutcome::Suboptimal(frame) => break frame,
            AcquireOutcome::Outdated if !reconfigured => {
                match surface.configure(device, window.backdrop_config) {
                    Ok(()) => {}
                    Err(err @ GpuError::DeviceLost { .. }) => return Err(err),
                    Err(_) => return Ok(()),
                }
                if let Some(dcomp) = window.dcomp.as_ref() {
                    let _ = dcomp.commit();
                }
                reconfigured = true;
            }
            AcquireOutcome::DeviceLost => {
                return Err(GpuError::DeviceLost {
                    message: String::from("backdrop surface reported device lost"),
                });
            }
            _ => return Ok(()),
        }
    };
    let (_, view) = surface.frame_handles(&frame);
    let mut rec = device.create_command_recorder(Some("zenui dcomp backdrop clear"));
    rec.clear_resource(
        view,
        ClearColor::from_premul_rgba8([bg_rgba[0], bg_rgba[1], bg_rgba[2], 255]),
    );
    match device.submit(device.finish_recorder(rec)) {
        Ok(()) => {}
        Err(err @ GpuError::DeviceLost { .. }) => return Err(err),
        Err(_) => return Ok(()),
    }
    match surface.present_full(frame, 0) {
        Ok(PresentOutcome::Presented) => {
            window.backdrop_color = Some(bg_rgba);
            Ok(())
        }
        Ok(PresentOutcome::Deferred) => Ok(()),
        Err(err @ GpuError::DeviceLost { .. }) => Err(err),
        Err(_) => Ok(()),
    }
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
                || !window.surface_config.can_direct_copy_present()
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
            let key = (
                new_w,
                new_h,
                dpi,
                rev,
                window.env_generation,
                window.interaction.generation(),
            );
            if !window.surface_needs_present
                && window.last_presented_geom == Some(key)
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

    pub(in crate::host) fn stage_resize_frame(
        &mut self,
        window: &mut WindowHost,
        width: u32,
        height: u32,
        dpi: u32,
    ) -> Result<(), HostError> {
        // 仅允许无需 Output Pass 的直拷呈现表面走直写交换链预渲染，避免绕过 HDR/FP16/PQ 转换。
        if !window.surface_config.can_direct_copy_present() {
            return Ok(());
        }
        let rev = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        let (mut snapshot, delta, snapshot_changed) = if let Some(cached) =
            window.last_snapshot.as_ref()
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
        if !self.ensure_surface_for_size(window, width, height)? {
            return Ok(());
        }
        // `ensure_surface_for_size` 重建表面后再次确认仍满足直拷直写资格（防止新建 HDR/PQ 表面误入直写分支）。
        if !window.surface_config.can_direct_copy_present() {
            return Ok(());
        }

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
        let scene = self.apply_row_windows(
            window,
            &mut snapshot,
            PendingScene { scene, row_windows },
            (width, height),
        )?;

        if let Err(GpuError::DeviceLost { .. }) =
            sync_backdrop_surface(&self.device, window, scene.palette().background)
        {
            window.persistent_target.invalidate();
            window.last_presented_geom = None;
            window.paint_requested = true;
            self.surface_lost()?;
            return Ok(());
        }

        // 任何尺寸变更（拖拽缩放、最大化、还原、贴靠或程序化缩放）均在 Phase 1 暂存清空离载层
        // 并按无省略绘制主交换链，待 Phase 2 随 `present` 原子提交，避免旧离载视觉残留与双绘。
        let offload_stage = window.offload.stage_empty(window.dcomp.as_ref());
        let _stats = window.paint.prepare(&scene);
        let target = target_config(window.surface_config.working_target_format(), width, height)?;
        if self.renderer_target != target {
            self.renderer.resize(target);
            self.renderer_target = target;
        }

        let mut reconfigured = false;
        let frame = loop {
            match self.next_surface_status(window)? {
                AcquireOutcome::Ok(frame) | AcquireOutcome::Suboptimal(frame) => break frame,
                AcquireOutcome::Timeout | AcquireOutcome::Occluded => {
                    window.paint_requested = true;
                    window.last_presented_geom = None;
                    return Ok(());
                }
                AcquireOutcome::Outdated if !reconfigured => {
                    window.persistent_target.invalidate();
                    window.surface_needs_present = true;
                    window.last_presented_geom = None;
                    let cfg = window.surface_config;
                    let device = self.device.clone();
                    match self.current_surface_mut(window)?.configure(&device, cfg) {
                        Ok(()) => {}
                        Err(GpuError::DeviceLost { .. }) => {
                            window.paint_requested = true;
                            self.surface_lost()?;
                            return Ok(());
                        }
                        Err(error) => return Err(HostError::Surface(error.to_string())),
                    }
                    if !offload_stage.dcomp_dirty
                        && let Some(dcomp) = window.dcomp.as_ref()
                    {
                        let _ = dcomp.commit();
                    }
                    reconfigured = true;
                }
                AcquireOutcome::Outdated => {
                    window.paint_requested = true;
                    window.last_presented_geom = None;
                    return Ok(());
                }
                AcquireOutcome::DeviceLost => {
                    window.persistent_target.invalidate();
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(());
                }
                AcquireOutcome::Validation => {
                    window.persistent_target.invalidate();
                    window.paint_requested = true;
                    self.validation_status()?;
                    return Ok(());
                }
            }
        };

        let (_, view) = self.current_surface(window)?.frame_handles(&frame);
        let mut rec = self
            .device
            .create_command_recorder(Some("zenui stage resize"));
        // `WM_NCCALCSIZE` 预渲染帧始终直写交换链并失效持久目标：尺寸变化本身必为全帧绘制，
        // 避免在缩放帧上分配临时持久纹理，也确保本帧若在 Phase 2 被丢弃时对持久目标零副作用。
        window.persistent_target.invalidate();
        if let Err(error) =
            self.renderer
                .render_prepared_with_recorder(&scene, &mut window.paint, view, &mut rec)
        {
            self.renderer.rollback_unsubmitted_frame();
            if reconfigured {
                return Err(HostError::Render(error));
            }
            self.surface_lost()?;
            return Ok(());
        }

        if let Err(error) = self.device.submit(self.device.finish_recorder(rec)) {
            self.renderer.rollback_unsubmitted_frame();
            if matches!(error, GpuError::DeviceLost { .. }) {
                window.persistent_target.invalidate();
                window.paint_requested = true;
                self.surface_lost()?;
                return Ok(());
            }
            if reconfigured {
                return Err(HostError::Render(zenui_render::RenderError::Render {
                    message: error.to_string(),
                }));
            }
            self.surface_lost()?;
            return Ok(());
        }
        self.renderer.clear_post_ephemeral_bgs();
        let _ = self.device.signal_and_wait_fence(RESIZE_FENCE_TIMEOUT_MS);
        window.staged_resize_frame = Some(StagedResizeFrame {
            frame,
            width,
            height,
            dpi,
            dcomp_force_commit: offload_stage.dcomp_dirty,
            scene,
            snapshot,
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
            if window.close_requested
                || host.latched_loss.is_some()
                || host.loss_phase != LossPhase::Clear
                || host.loss.is_lost()
            {
                window.last_presented_geom = None;
                window.paint_requested = true;
                return Ok(());
            }
            let (actual_w, actual_h) = client_size(window.hwnd())?;
            if actual_w == 0
                || actual_h == 0
                || actual_w != staged.width
                || actual_h != staged.height
            {
                // 系统或钩子修改了最终客户区尺寸：丢弃暂存帧释放后备缓冲，并清除去重基线交由 `WM_SIZE` 兜底渲染。
                window.last_presented_geom = None;
                window.paint_requested = true;
                return Ok(());
            }
            // 安全：`hwnd` 由窗口条目持有。
            let actual_dpi = unsafe { GetDpiForWindow(window.hwnd()) };
            if actual_dpi != staged.dpi {
                window.last_presented_geom = None;
                window.paint_requested = true;
                return Ok(());
            }

            let present_outcome = {
                #[cfg(test)]
                let forced = host.forced_present_outcomes.pop_front();
                #[cfg(not(test))]
                let forced: Option<PresentOutcome> = None;
                if matches!(forced, Some(PresentOutcome::Deferred)) {
                    drop(staged.frame);
                    let full = [zenui_gpu::RectU32::new(0, 0, staged.width, staged.height)];
                    host.current_surface_mut(window)?
                        .note_present_deferred(&full);
                    Ok(PresentOutcome::Deferred)
                } else {
                    host.current_surface_mut(window)?
                        .present_full(staged.frame, 0)
                }
            };
            match present_outcome {
                Ok(PresentOutcome::Presented) => {}
                Ok(PresentOutcome::Deferred) => {
                    window.last_presented_geom = None;
                    window.paint_requested = true;
                    request_repaint(window);
                    return Ok(());
                }
                Err(GpuError::DeviceLost { .. }) => {
                    window.persistent_target.invalidate();
                    window.last_presented_geom = None;
                    window.paint_requested = true;
                    host.surface_lost()?;
                    return Ok(());
                }
                Err(error) => return Err(HostError::Surface(error.to_string())),
            }
            window.surface_needs_present = false;
            if let Some(dcomp) = window.dcomp.as_mut() {
                dcomp.update_clip_and_commit_with_force(
                    staged.width,
                    staged.height,
                    staged.dcomp_force_commit,
                )?;
                window.offload.mark_committed();
            }
            #[cfg(test)]
            {
                host.counters.presents += 1;
                host.counters.two_phase_commits += 1;
            }
            host.presented_since_rebuild = true;
            if host.loss_phase == LossPhase::AwaitingPresent && host.loss.clear_if(host.loss_epoch)
            {
                host.loss_phase = LossPhase::Clear;
                host.loss_epoch = 0;
                host.recovery_attempts = 0;
                host.attempt_adapter = None;
            }
            let scene_rev = staged.snapshot.revision();
            let facts_changed = commit_scene(host, window, &staged.snapshot, staged.scene);
            window.paint.commit();
            window.paint_region = false;
            // 安全：仅清除本窗口更新区域，避免冗余 `WM_PAINT`。
            unsafe {
                let _ = ValidateRect(Some(window.hwnd()), None);
            }
            window.preserve_press_on_next_rebuild = false;
            window.paint_requested = facts_changed;
            window.last_presented_geom = Some((
                staged.width,
                staged.height,
                actual_dpi,
                scene_rev,
                window.env_generation,
                window.interaction.generation(),
            ));
            host.position_ime(window, &staged.snapshot);
            let caret_became_visible = host.sync_caret_blink_timer(window, &staged.snapshot);
            host.adopt_rendered_snapshot(window, staged.snapshot);
            if facts_changed || caret_became_visible {
                window.paint_requested = true;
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
                let rev_matches = window.last_snapshot.is_some() && window.snapshot_revision == rev;
                let key = (
                    w,
                    h,
                    dpi,
                    rev,
                    window.env_generation,
                    window.interaction.generation(),
                );
                if !window.surface_needs_present
                    && window.last_presented_geom == Some(key)
                    && !window.paint_requested
                    && rev_matches
                {
                    // 安全：本尺寸已由 Phase 2 完整呈现，清除更新区域避免后续冗余 `WM_PAINT`。
                    unsafe {
                        let _ = ValidateRect(Some(hwnd), None);
                    }
                    return;
                }
            }
        }
        self.paint(hwnd);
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
