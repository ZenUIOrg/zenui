//! GPU 渲染目标配置、无头上下文、图像缓存诊断与错误类型。

use std::error::Error;
use std::fmt;

use zenui_gpu::{
    BackendCapabilities, DeviceRequest, Extent3d, GpuAdapterInfo, GpuError, ReadbackPixels,
    RenderBackend, RenderDevice, SubpixelLayout, TextureFormat, TextureId as GpuTextureId,
};

use super::{PlatformBackend, PlatformDevice};

/// 渲染目标的物理像素格式、尺寸与每表面子像素条纹排布。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderTargetConfig {
    pub(super) format: TextureFormat,
    pub(super) width: u16,
    pub(super) height: u16,
    pub(super) subpixel_layout: SubpixelLayout,
}

impl RenderTargetConfig {
    /// 接受 `Bgra8Unorm`、`Bgra8UnormSrgb` 与 `Rgba16Float`（扩展线性 FP16 轨），并要求非零尺寸（默认 `SubpixelLayout::Unknown` 灰阶文本）。
    pub fn new(format: TextureFormat, width: u16, height: u16) -> Result<Self, RenderError> {
        if !matches!(
            format,
            TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb | TextureFormat::Rgba16Float
        ) {
            return Err(RenderError::UnsupportedFormat { format });
        }
        if width == 0 || height == 0 {
            return Err(RenderError::InvalidTargetSize { width, height });
        }
        Ok(Self {
            format,
            width,
            height,
            subpixel_layout: SubpixelLayout::Unknown,
        })
    }

    /// 目标是否运行在 `LinearExtendedFP16`（`Rgba16Float` 扩展线性色域）管线轨上。
    #[must_use]
    pub const fn is_linear_fp16(self) -> bool {
        matches!(self.format, TextureFormat::Rgba16Float)
    }

    /// 绑定当前表面所在显示器的子像素条纹排布（不透明主目标且设备支持双源混合时启用原生 LCD 文本）。
    #[must_use]
    pub const fn with_subpixel_layout(mut self, subpixel_layout: SubpixelLayout) -> Self {
        self.subpixel_layout = subpixel_layout;
        self
    }

    /// 返回当前表面配置的子像素条纹排布。
    #[must_use]
    pub const fn subpixel_layout(self) -> SubpixelLayout {
        self.subpixel_layout
    }

    /// 从后端无关的 [`TextureFormat`] 构造目标配置；接受 `Bgra8Unorm`、`Bgra8UnormSrgb` 与 `Rgba16Float` 且尺寸非零。
    pub fn from_gpu_format(
        format: TextureFormat,
        width: u16,
        height: u16,
    ) -> Result<Self, RenderError> {
        Self::new(format, width, height)
    }

    /// 目标视图必须匹配的纹理格式。
    pub const fn format(self) -> TextureFormat {
        self.format
    }

    /// 目标视图必须匹配的后端无关纹理格式。
    pub const fn gpu_format(self) -> TextureFormat {
        self.format
    }

    /// 目标视图必须匹配的物理宽度。
    pub const fn width(self) -> u16 {
        self.width
    }

    /// 目标视图必须匹配的物理高度。
    pub const fn height(self) -> u16 {
        self.height
    }
}

/// 经当前平台原生 [`PlatformBackend`] 创建的无头 GPU 设备上下文；适配器或设备不可用时返回明确错误。
pub struct GpuContext {
    backend: PlatformDevice,
}

impl GpuContext {
    /// 请求默认适配器与设备（经 [`PlatformBackend::create_headless_device`]）。没有可用适配器时返回 [`RenderError::NoAdapter`]。
    pub fn new() -> Result<Self, RenderError> {
        Self::with_request(&DeviceRequest::default())
    }

    /// 按显式 [`DeviceRequest`] 创建无头 GPU 设备上下文。
    pub fn with_request(request: &DeviceRequest) -> Result<Self, RenderError> {
        let backend = PlatformBackend::default()
            .create_headless_device(request)
            .map_err(|error| match error {
                GpuError::NoAdapter => RenderError::NoAdapter,
                GpuError::NoDevice { message } => RenderError::NoDevice { message },
                other => RenderError::Render {
                    message: other.to_string(),
                },
            })?;
        Ok(Self { backend })
    }

    /// 后端无关的当前平台设备（实现 [`zenui_gpu::RenderDevice`]）。
    pub const fn backend_device(&self) -> &PlatformDevice {
        &self.backend
    }

    /// 当前设备的适配器诊断信息。
    pub fn adapter_info(&self) -> &GpuAdapterInfo {
        self.backend.adapter_info()
    }

    /// 当前设备的后端无关能力矩阵。
    pub fn capabilities(&self) -> &BackendCapabilities {
        self.backend.capabilities()
    }

    /// 经 [`RenderDevice::readback_texture`] 读回指定离屏纹理像素。
    pub fn readback_texture(
        &self,
        texture: GpuTextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, RenderError> {
        self.backend
            .readback_texture(texture, extent, format)
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })
    }
}

/// 渲染器的图像纹理缓存计数；用于诊断与离屏回归。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageTextureStats {
    pub(super) epoch: u64,
    pub(super) uploads: u64,
    pub(super) resident: usize,
}

impl ImageTextureStats {
    /// 当前渲染器的设备代际。
    pub const fn epoch(self) -> u64 {
        self.epoch
    }

    /// 本渲染器累计上传的图像纹理数；设备代际内每份内容只上传一次。
    pub const fn uploads(self) -> u64 {
        self.uploads
    }

    /// 当前仍驻留的纹理数。
    pub const fn resident(self) -> usize {
        self.resident
    }
}

/// GPU 渲染失败；没有 panics。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// 没有可用的 GPU 适配器。
    NoAdapter,
    /// 适配器拒绝创建设备。
    NoDevice {
        /// 底层错误描述。
        message: String,
    },
    /// 目标格式不是受支持的 BGRA 格式。
    UnsupportedFormat {
        /// 被拒绝的格式。
        format: TextureFormat,
    },
    /// 目标尺寸为零。
    InvalidTargetSize {
        /// 请求的物理宽度。
        width: u16,
        /// 请求的物理高度。
        height: u16,
    },
    /// 图像超出设备允许的 2D 纹理尺寸。
    ImageTooLarge {
        /// 图像像素宽度。
        width: u32,
        /// 图像像素高度。
        height: u32,
        /// 当前设备的最大 2D 纹理边长。
        limit: u32,
    },
    /// 原生 GPU 渲染失败。
    Render {
        /// 底层错误描述。
        message: String,
    },
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter => f.write_str("no usable GPU adapter"),
            Self::NoDevice { message } => write!(f, "GPU device creation failed: {message}"),
            Self::UnsupportedFormat { format } => {
                write!(f, "unsupported render target format {format:?}")
            }
            Self::InvalidTargetSize { width, height } => {
                write!(
                    f,
                    "render target size must be non-zero, got {width}x{height}"
                )
            }
            Self::ImageTooLarge {
                width,
                height,
                limit,
            } => write!(
                f,
                "image {width}x{height} exceeds the maximum texture size {limit}"
            ),
            Self::Render { message } => write!(f, "GPU rendering failed: {message}"),
        }
    }
}

impl Error for RenderError {}
