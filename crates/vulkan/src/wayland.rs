//! Linux Wayland 协议协商、Explicit Sync 判定与 X11/无头优雅降级状态机。
//!
//! 关键不变量（Stage 5）：
//! - 优先探测 Wayland 合成器提供的 `wp_linux_drm_syncobj_v1`（显式同步）、`wp_color_management_v1`
//!   （宽色域/HDR）与 `zwp_linux_dmabuf_v1`（零拷贝外部表面）；
//! - 缺失 `wp_linux_drm_syncobj_v1` 时自动回退至 Wayland 隐式同步（禁止伪报 Explicit Sync）；
//! - 缺失 `wp_color_management_v1` 时将宽色域/HDR 请求安全降级为 `LegacySrgb8`（`Bgra8Unorm`）；
//! - 缺失 Wayland 或核心 `xdg_toplevel` 时按环境回退至 X11（`VK_KHR_xcb_surface`）或无头离屏模式。

use zenui_gpu::{ColorSpace, TextureFormat};

/// 探测到的 Linux 窗口显示服务类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxDisplayServer {
    /// 原生 Wayland 合成器会话。
    Wayland,
    /// X11 / XWayland 会话。
    X11,
    /// 无显示器无头会话（仅离屏渲染与读回）。
    Headless,
}

/// 探测到的 Wayland 全局协议与设备同步扩展集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WaylandProtocolCaps {
    /// 是否存在 `xdg_wm_base` / `xdg_toplevel`。
    pub xdg_shell: bool,
    /// 是否支持 `wp_linux_drm_syncobj_v1`（显式同步）。
    pub drm_syncobj_v1: bool,
    /// 是否支持 `wp_color_management_v1`（色彩管理 / 宽色域 / HDR）。
    pub color_management_v1: bool,
    /// 是否支持 `zwp_linux_dmabuf_v1`（DMA-BUF 外部表面零拷贝导入）。
    pub linux_dmabuf_v1: bool,
    /// Vulkan 设备是否支持 `VK_KHR_timeline_semaphore` / `VK_KHR_external_semaphore_fd`。
    pub vk_explicit_sync_ready: bool,
    /// 是否具备 X11 回退能力。
    pub x11_fallback_available: bool,
}

/// 协商后的 Linux 呈现执行计划。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinuxPresentationPlan {
    /// 实际采用的显示服务路径。
    pub display_server: LinuxDisplayServer,
    /// 是否启用 `wp_linux_drm_syncobj_v1` 显式同步。
    pub explicit_sync_enabled: bool,
    /// 是否启用 `zwp_linux_dmabuf_v1` 零拷贝外部表面导入。
    pub dmabuf_import_enabled: bool,
    /// 协商后实际使用的表面色彩空间。
    pub effective_color_space: ColorSpace,
    /// 协商后实际使用的交换链纹理格式。
    pub effective_format: TextureFormat,
}

/// 根据目标显示服务、探测到的 Wayland 协议能力与请求色彩空间协商确定性呈现计划。
#[must_use]
pub fn negotiate_linux_presentation(
    preferred_server: LinuxDisplayServer,
    caps: WaylandProtocolCaps,
    requested_color_space: ColorSpace,
) -> LinuxPresentationPlan {
    match preferred_server {
        LinuxDisplayServer::Wayland if caps.xdg_shell => {
            let explicit_sync_enabled = caps.drm_syncobj_v1 && caps.vk_explicit_sync_ready;
            let (effective_color_space, effective_format) =
                if caps.color_management_v1 && requested_color_space != ColorSpace::LegacySrgb8 {
                    match requested_color_space {
                        ColorSpace::PqBt2020 => (ColorSpace::PqBt2020, TextureFormat::Rgb10a2Unorm),
                        _ => (ColorSpace::LinearScRgb, TextureFormat::Rgba16Float),
                    }
                } else {
                    (ColorSpace::LegacySrgb8, TextureFormat::Bgra8Unorm)
                };
            LinuxPresentationPlan {
                display_server: LinuxDisplayServer::Wayland,
                explicit_sync_enabled,
                dmabuf_import_enabled: caps.linux_dmabuf_v1,
                effective_color_space,
                effective_format,
            }
        }
        LinuxDisplayServer::Wayland if caps.x11_fallback_available => LinuxPresentationPlan {
            display_server: LinuxDisplayServer::X11,
            explicit_sync_enabled: false,
            dmabuf_import_enabled: false,
            effective_color_space: ColorSpace::LegacySrgb8,
            effective_format: TextureFormat::Bgra8Unorm,
        },
        LinuxDisplayServer::X11 => LinuxPresentationPlan {
            display_server: LinuxDisplayServer::X11,
            explicit_sync_enabled: false,
            dmabuf_import_enabled: false,
            effective_color_space: ColorSpace::LegacySrgb8,
            effective_format: TextureFormat::Bgra8Unorm,
        },
        _ => LinuxPresentationPlan {
            display_server: LinuxDisplayServer::Headless,
            explicit_sync_enabled: false,
            dmabuf_import_enabled: false,
            effective_color_space: ColorSpace::LegacySrgb8,
            effective_format: TextureFormat::Bgra8Unorm,
        },
    }
}
