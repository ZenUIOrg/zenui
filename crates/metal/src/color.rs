//! macOS CoreAnimation `CAMetalLayer` EDR 色彩契约、跨屏通知失效与 ProMotion 节拍器。
//!
//! 关键不变量（ADR-0097 / Stage 5）：
//! - `LinearEdr` 使用 `kCGColorSpaceExtendedLinearSRGB` + `wantsExtendedDynamicRangeContent = true` +
//!   `Rgba16Float` 后备纹理；Apple EDR 原生定义 `1.0 = 当前显示 SDR 白点`，因此 SDR 内容保持
//!   `1.0 -> 1.0` 严格恒等不缩放，仅将 `NSScreen.maximumExtendedDynamicRangeColorComponentValue`
//!   作为高光色调映射/软夹紧上限；
//! - 监听 `NSApplication.didChangeScreenParametersNotification` 与 `NSWindow.didChangeScreenNotification`，
//!   窗口跨 SDR / XDR 屏移动或显示参数变更时递增纪元并触发全缓冲重新预热；
//! - ProMotion 自适应刷新率（24–120 Hz）按目标刷新周期计算帧预算与静止降频策略。

use zenui_gpu::{ColorSpace, OutputColorTransformMode, SurfaceConfig, TextureFormat};

/// `CAMetalLayer` 色彩空间配置（纯值描述，供跨平台测试与 macOS 原生桥接共用）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetalLayerColorConfig {
    /// 对应 `CAMetalLayer.pixelFormat` 的规范纹理格式。
    pub format: TextureFormat,
    /// 是否开启 `CAMetalLayer.wantsExtendedDynamicRangeContent`。
    pub wants_edr: bool,
    /// CoreGraphics 色彩空间名（`kCGColorSpaceSRGB` 或 `kCGColorSpaceExtendedLinearSRGB`）。
    pub cg_color_space_name: &'static str,
    /// 输出通道色彩变换模式（`LinearEdr` 严格保持 `1.0 -> 1.0` 并将 `edr_headroom` 仅作高光上限）。
    pub output_mode: OutputColorTransformMode,
    /// 当前屏幕可用 EDR 峰值余量（`>= 1.0`，SDR 屏为 `1.0`）。
    pub edr_headroom: f32,
}

/// CoreGraphics 标准 sRGB 名称常量。
pub const CG_COLOR_SPACE_SRGB: &str = "kCGColorSpaceSRGB";
/// CoreGraphics 扩展线性 sRGB 名称常量（与 ZenUI 扩展线性 BT.709 工作空间零矩阵对齐）。
pub const CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB: &str = "kCGColorSpaceExtendedLinearSRGB";

/// 从 [`SurfaceConfig`] 派生 `CAMetalLayer` 色彩配置。
///
/// 在 macOS 上：
/// - `LegacySrgb8` 走 `Bgra8Unorm` + `kCGColorSpaceSRGB` + `wants_edr = false`；
/// - `LinearEdr` 走 `Rgba16Float` + `kCGColorSpaceExtendedLinearSRGB` + `wants_edr = true`，
///   保持 `1.0 -> 1.0` 并将 `edr_headroom` 钳制至 `>= 1.0` 仅作高光软肩上限；
/// - 若请求 Windows 专有 `LinearScRgb`/`PqBt2020`，安全回退到 `LinearEdr`（`Rgba16Float`）。
#[must_use]
pub fn resolve_metal_layer_color_config(config: &SurfaceConfig) -> MetalLayerColorConfig {
    let headroom = if config.edr_headroom.is_finite() {
        config.edr_headroom.clamp(1.0, 16.0)
    } else {
        1.0
    };
    match config.color_space {
        ColorSpace::LegacySrgb8 => MetalLayerColorConfig {
            format: TextureFormat::Bgra8Unorm,
            wants_edr: false,
            cg_color_space_name: CG_COLOR_SPACE_SRGB,
            output_mode: OutputColorTransformMode::Identity,
            edr_headroom: 1.0,
        },
        ColorSpace::LinearEdr | ColorSpace::LinearScRgb | ColorSpace::PqBt2020 => {
            MetalLayerColorConfig {
                format: TextureFormat::Rgba16Float,
                wants_edr: true,
                cg_color_space_name: CG_COLOR_SPACE_EXTENDED_LINEAR_SRGB,
                output_mode: OutputColorTransformMode::MacOsLinearEdr,
                edr_headroom: headroom,
            }
        }
    }
}

/// macOS 屏幕变化通知来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenNotificationKind {
    /// `NSApplication.didChangeScreenParametersNotification`（显示器插拔/分辨率/HDR 参数变化）。
    ApplicationScreenParameters,
    /// `NSWindow.didChangeScreenNotification`（窗口拖入另一块 SDR/XDR 屏幕）。
    WindowDidChangeScreen,
}

/// 跨屏幕 EDR / DPI 参数变更状态机。
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenChangeTracker {
    screen_epoch: u64,
    edr_headroom: f32,
    backing_scale: f32,
    needs_surface_reconfigure: bool,
}

impl ScreenChangeTracker {
    /// 初始化屏幕参数跟踪器。
    #[must_use]
    pub fn new(edr_headroom: f32, backing_scale: f32) -> Self {
        Self {
            screen_epoch: 1,
            edr_headroom: sanitize_headroom(edr_headroom),
            backing_scale: sanitize_scale(backing_scale),
            needs_surface_reconfigure: false,
        }
    }

    /// 处理 macOS 屏幕参数或窗口跨屏通知；仅当 EDR 余量或缩放因子真实变化时递增纪元并置重配标记。
    pub fn on_notification(
        &mut self,
        _kind: ScreenNotificationKind,
        new_edr_headroom: f32,
        new_backing_scale: f32,
    ) -> bool {
        let h = sanitize_headroom(new_edr_headroom);
        let s = sanitize_scale(new_backing_scale);
        if (h - self.edr_headroom).abs() > 1e-4 || (s - self.backing_scale).abs() > 1e-4 {
            self.edr_headroom = h;
            self.backing_scale = s;
            self.screen_epoch = self.screen_epoch.wrapping_add(1).max(1);
            self.needs_surface_reconfigure = true;
            return true;
        }
        false
    }

    /// 读取并清除待重配标记。
    pub fn take_reconfigure_needed(&mut self) -> bool {
        std::mem::replace(&mut self.needs_surface_reconfigure, false)
    }

    /// 当前单调递增的屏幕纪元号。
    #[must_use]
    pub const fn screen_epoch(&self) -> u64 {
        self.screen_epoch
    }

    /// 当前有效 EDR 余量（`>= 1.0`）。
    #[must_use]
    pub const fn edr_headroom(&self) -> f32 {
        self.edr_headroom
    }

    /// 当前有效 Retina 缩放比（`> 0.0`）。
    #[must_use]
    pub const fn backing_scale(&self) -> f32 {
        self.backing_scale
    }
}

/// ProMotion 自适应刷新率节拍策略（24–120 Hz VRR）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProMotionCadence {
    /// 显示器最低支持刷新率（Hz，非 ProMotion 屏等于 `max_hz`）。
    pub min_hz: u32,
    /// 显示器最高支持刷新率（Hz，如 ProMotion 为 `120`）。
    pub max_hz: u32,
    /// 当前目标刷新率（Hz）。
    pub preferred_hz: u32,
}

impl ProMotionCadence {
    /// 构造标准 120 Hz ProMotion 显示器节拍（24–120 Hz）。
    #[must_use]
    pub const fn promotion_120hz() -> Self {
        Self {
            min_hz: 24,
            max_hz: 120,
            preferred_hz: 120,
        }
    }

    /// 构造固定 60 Hz 外部显示器节拍。
    #[must_use]
    pub const fn fixed_60hz() -> Self {
        Self {
            min_hz: 60,
            max_hz: 60,
            preferred_hz: 60,
        }
    }

    /// 根据当前交互/动画负载选择目标刷新率：滚动/动画时拉满 `max_hz`，静止时回落至 `min_hz` 省电。
    #[must_use]
    pub const fn select_for_activity(self, active_motion: bool) -> Self {
        let preferred = if active_motion {
            self.max_hz
        } else if self.min_hz > 0 && self.min_hz <= self.max_hz {
            self.min_hz
        } else {
            self.max_hz
        };
        Self {
            preferred_hz: preferred,
            ..self
        }
    }

    /// 当前目标刷新率对应的单帧时间预算（微秒）。
    #[must_use]
    pub const fn frame_budget_us(self) -> u64 {
        let hz = if self.preferred_hz == 0 {
            60
        } else {
            self.preferred_hz
        };
        1_000_000 / hz as u64
    }
}

fn sanitize_headroom(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(1.0, 16.0)
    } else {
        1.0
    }
}

fn sanitize_scale(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v.clamp(0.5, 8.0)
    } else {
        1.0
    }
}
