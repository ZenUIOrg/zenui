//! 纹理维度、像素格式、双轨色彩空间、每表面子像素几何、混合态与采样器描述。

use std::ops::{BitAnd, BitOr, BitOrAssign};

/// 纹理维度（同时支持 2D 渲染目标/图集与 3D 查找表）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureDimension {
    /// 二维纹理。
    D2,
    /// 三维纹理（如 Spandrel `96×96×32` 3D LUT）。
    D3,
}

/// 后端无关纹理格式封闭集合。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    /// 单通道 8-bit 归一化无符号格式（灰阶字形、图标掩码、`mask_accum_a/b`、嵌套裁剪栈）。
    R8Unorm,
    /// 四通道 8-bit 线性 RGBA。
    Rgba8Unorm,
    /// 四通道 8-bit 线性 BGRA（Windows 默认 `LegacySrgb8` 交换链与离屏目标）。
    Bgra8Unorm,
    /// 四通道 8-bit sRGB 编码 BGRA。
    Bgra8UnormSrgb,
    /// 单通道 16-bit 浮点（Spandrel 3D LUT）。
    R16Float,
    /// 四通道 16-bit 浮点（`LinearExtendedFP16` 宽色域/HDR 工作与输出目标）。
    Rgba16Float,
    /// 10-10-10-2 归一化无符号格式（不透明 `PqBt2020` HDR10 交换链）。
    Rgb10a2Unorm,
    /// 双通道 16-bit 无符号整数（Slug 曲线带索引纹理）。
    Rg16Uint,
    /// 单通道 32-bit 无符号整数。
    R32Uint,
    /// 16-bit 归一化深度格式（条件 Early-Z 深度预通）。
    Depth16Unorm,
    /// 24-bit 深度格式。
    Depth24Plus,
    /// 32-bit 浮点深度格式。
    Depth32Float,
}

impl TextureFormat {
    /// 单纹素字节数（`Depth24Plus` 按 4 字节对齐估算）。
    #[must_use]
    pub const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::R8Unorm => 1,
            Self::R16Float | Self::Depth16Unorm => 2,
            Self::Rgba8Unorm
            | Self::Bgra8Unorm
            | Self::Bgra8UnormSrgb
            | Self::Rgb10a2Unorm
            | Self::Rg16Uint
            | Self::R32Uint
            | Self::Depth24Plus
            | Self::Depth32Float => 4,
            Self::Rgba16Float => 8,
        }
    }

    /// 是否为深度格式。
    #[must_use]
    pub const fn is_depth(self) -> bool {
        matches!(
            self,
            Self::Depth16Unorm | Self::Depth24Plus | Self::Depth32Float
        )
    }

    /// 是否为浮点颜色格式（硬件固定功能 `One/One/Add` 不会自动夹紧至 `[0, 1]`）。
    #[must_use]
    pub const fn is_float(self) -> bool {
        matches!(self, Self::R16Float | Self::Rgba16Float)
    }

    /// 是否为硬件 sRGB 传递函数格式。
    #[must_use]
    pub const fn is_srgb(self) -> bool {
        matches!(self, Self::Bgra8UnormSrgb)
    }

    /// 是否为硬件自动夹紧 `[0, 1]` 的归一化无符号颜色格式。
    #[must_use]
    pub const fn is_unorm_color(self) -> bool {
        matches!(
            self,
            Self::R8Unorm
                | Self::Rgba8Unorm
                | Self::Bgra8Unorm
                | Self::Bgra8UnormSrgb
                | Self::Rgb10a2Unorm
        )
    }
}

/// 纹理用途位标志。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TextureUsages(u32);

impl TextureUsages {
    /// 空用途。
    pub const EMPTY: Self = Self(0);
    /// 可作为渲染通道颜色或深度附件。
    pub const RENDER_ATTACHMENT: Self = Self(1 << 0);
    /// 可绑定为着色器只读采样纹理。
    pub const TEXTURE_BINDING: Self = Self(1 << 1);
    /// 可作为存储纹理绑定。
    pub const STORAGE_BINDING: Self = Self(1 << 2);
    /// 可作为拷贝操作源纹理。
    pub const COPY_SRC: Self = Self(1 << 3);
    /// 可作为拷贝或上传目标纹理。
    pub const COPY_DST: Self = Self(1 << 4);

    /// 返回是否包含 `other` 的全部标志位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 返回原始位掩码。
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl BitOr for TextureUsages {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for TextureUsages {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for TextureUsages {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// 缓冲区用途位标志。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BufferUsages(u32);

impl BufferUsages {
    /// 空用途。
    pub const EMPTY: Self = Self(0);
    /// 顶点或实例属性缓冲。
    pub const VERTEX: Self = Self(1 << 0);
    /// 索引缓冲。
    pub const INDEX: Self = Self(1 << 1);
    /// Uniform 常量缓冲。
    pub const UNIFORM: Self = Self(1 << 2);
    /// 只读或读写存储缓冲。
    pub const STORAGE: Self = Self(1 << 3);
    /// 拷贝源缓冲。
    pub const COPY_SRC: Self = Self(1 << 4);
    /// 拷贝或 CPU 写入目标缓冲。
    pub const COPY_DST: Self = Self(1 << 5);
    /// CPU 可映射读回缓冲。
    pub const MAP_READ: Self = Self(1 << 6);
    /// CPU 可持久映射写入缓冲。
    pub const MAP_WRITE: Self = Self(1 << 7);

    /// 返回是否包含 `other` 的全部标志位。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// 返回原始位掩码。
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }
}

impl BitOr for BufferUsages {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for BufferUsages {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

/// 三维纹理或拷贝区域尺寸。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Extent3d {
    /// 宽度（像素）。
    pub width: u32,
    /// 高度（像素）。
    pub height: u32,
    /// 深度或数组层数（2D 纹理为 1）。
    pub depth_or_array_layers: u32,
}

impl Extent3d {
    /// 构造单个 2D 纹理尺寸。
    #[must_use]
    pub const fn d2(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            depth_or_array_layers: 1,
        }
    }

    /// 构造 3D 纹理尺寸。
    #[must_use]
    pub const fn d3(width: u32, height: u32, depth: u32) -> Self {
        Self {
            width,
            height,
            depth_or_array_layers: depth,
        }
    }
}

/// 三维纹理拷贝起点坐标。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Origin3d {
    /// X 起点（像素）。
    pub x: u32,
    /// Y 起点（像素）。
    pub y: u32,
    /// Z 起点或数组层下标。
    pub z: u32,
}

impl Origin3d {
    /// 原点 `(0, 0, 0)`。
    pub const ZERO: Self = Self { x: 0, y: 0, z: 0 };

    /// 构造 2D 起点 `(x, y, 0)`。
    #[must_use]
    pub const fn d2(x: u32, y: u32) -> Self {
        Self { x, y, z: 0 }
    }
}

/// 物理像素整数矩形（用于裁剪框、局部脏区与外部纹理源裁切）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RectU32 {
    /// 左上角 X。
    pub x: u32,
    /// 左上角 Y。
    pub y: u32,
    /// 宽度（像素）。
    pub width: u32,
    /// 高度（像素）。
    pub height: u32,
}

impl RectU32 {
    /// 构造整数矩形。
    #[must_use]
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// 面积为零时返回 `true`。
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// 渲染通道光栅视口矩形与深度范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportRect {
    /// 左上角 X。
    pub x: f32,
    /// 左上角 Y。
    pub y: f32,
    /// 视口宽度。
    pub width: f32,
    /// 视口高度。
    pub height: f32,
    /// 最小深度（通常为 `0.0`）。
    pub min_depth: f32,
    /// 最大深度（通常为 `1.0`）。
    pub max_depth: f32,
}

/// 每表面显式色彩空间契约。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSpace {
    /// 既有 8-bit 非 sRGB 兼容轨（`Bgra8Unorm` 直通，保护既有 CSS sRGB 渲染金图）。
    #[default]
    LegacySrgb8,
    /// Windows 扩展线性 scRGB（`Rgba16Float` + `DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`）。
    LinearScRgb,
    /// macOS 扩展线性 EDR（`Rgba16Float` + `kCGColorSpaceExtendedLinearSRGB`，`1.0 = SDR white`）。
    LinearEdr,
    /// Windows 不透明 HDR10 PQ BT.2020（`Rgb10a2Unorm` + `DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020`）。
    PqBt2020,
}

/// 各色彩空间在交换链上的呈现支持位标志（对应 DXGI `CheckColorSpaceSupport` 等探测结果）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ColorSpaceSupportFlags(u32);

impl ColorSpaceSupportFlags {
    /// 支持 `LegacySrgb8` 呈现。
    pub const LEGACY_SRGB8: Self = Self(1 << 0);
    /// 支持 `LinearScRgb` 呈现。
    pub const LINEAR_SC_RGB: Self = Self(1 << 1);
    /// 支持 `LinearEdr` 呈现。
    pub const LINEAR_EDR: Self = Self(1 << 2);
    /// 支持 `PqBt2020` 呈现（须满足 `DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT`）。
    pub const PQ_BT2020: Self = Self(1 << 3);

    /// 查询给定色彩空间是否支持直接呈现。
    #[must_use]
    pub const fn supports(self, color_space: ColorSpace) -> bool {
        let bit = match color_space {
            ColorSpace::LegacySrgb8 => Self::LEGACY_SRGB8.0,
            ColorSpace::LinearScRgb => Self::LINEAR_SC_RGB.0,
            ColorSpace::LinearEdr => Self::LINEAR_EDR.0,
            ColorSpace::PqBt2020 => Self::PQ_BT2020.0,
        };
        (self.0 & bit) != 0
    }
}

impl BitOr for ColorSpaceSupportFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

/// Windows 显示器高级色彩模式（经 DisplayConfig 探测，用于区分 SDR / ACM / HDR 缩放分支）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowsColorMode {
    /// 常规 SDR 显示模式（扩展线性输出保持恒等，不做 `/ 80` 缩放）。
    #[default]
    Sdr,
    /// Windows 11 自动色彩管理（ACM）宽色域 SDR 模式（输出保持恒等）。
    WideColorGamutSdr,
    /// 系统已启用 HDR（scRGB 仅对 `.rgb` 乘 `sdr_white_level_nits / 80.0`，保持 `.a` 不变）。
    Hdr,
}

/// 每表面显示器子像素物理排布（支持横竖多屏混插，绝不置于全局设备能力）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SubpixelLayout {
    /// 未知、非条纹或旋转屏幕；禁止水平 LCD 双源混合并回退单通道灰阶。
    #[default]
    Unknown,
    /// 水平从左到右 `[R | G | B]` 条纹。
    Rgb,
    /// 水平从左到右 `[B | G | R]` 条纹（仅重排空间覆盖率，保持前景色 RGB 通道不变）。
    Bgr,
    /// 垂直 `[R | G | B]` 条纹。
    VerticalRgb,
    /// 垂直 `[B | G | R]` 条纹。
    VerticalBgr,
}

impl SubpixelLayout {
    /// 是否支持水平 LCD 亚像素双源渲染。
    #[must_use]
    pub const fn is_horizontal_lcd(self) -> bool {
        matches!(self, Self::Rgb | Self::Bgr)
    }
}

/// 渲染通道目标的不透明度类别，用于在编译/调度期静态门控 LCD 双源混合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TargetOpacityClass {
    /// 保证目标 Alpha 恒为 `1.0` 的不透明扫描输出目标。
    #[default]
    OpaqueScanout,
    /// 携带透明通道的离屏图层或透明合成表面（静态路由单通道预乘灰阶文本）。
    AlphaBearing,
}

/// 窗口级色彩工作轨请求（默认 `LegacySrgb8`，显式开启宽色域/HDR 时选 `LinearExtendedFp16`）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowColorTrack {
    /// 默认 8-bit 非 sRGB 兼容轨（`Bgra8Unorm` 直通，保持既有 CSS sRGB 与组件金图一致）。
    #[default]
    LegacySrgb8,
    /// 扩展线性 FP16 工作轨（内部统一扩展线性 BT.709/sRGB 原色且 `1.0 = SDR white`）。
    ///
    /// 当 `prefer_pq_bt2020 == true` 且同时满足“不透明交换链 + `WindowsColorMode::Hdr` +
    /// `PRESENT` 呈现支持”三重门禁时优先使用 `Rgb10a2Unorm` HDR10 `PqBt2020`，否则自动确定性回退至
    /// `LinearScRgb` / `LinearEdr`（`Rgba16Float`）或 `LegacySrgb8`。
    LinearExtendedFp16 {
        /// 是否在满足三重门禁的不透明 HDR 表面上优先尝试 `PqBt2020`（`Rgb10a2Unorm`）。
        prefer_pq_bt2020: bool,
    },
}

/// `LinearExtendedFP16` 输出 Pass 按目标 `ColorSpace` 与显示模式分支的精确变换模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OutputColorTransformMode {
    /// 恒等输出（`out = in`）：用于 `LegacySrgb8` 直通，以及 `LinearScRgb` 在 `Sdr` / `WideColorGamutSdr` 下防中灰过曝。
    Identity,
    /// Windows HDR 线性 scRGB：仅缩放 `.rgb * (sdr_white_level_nits / 80.0)` 并严格保持 `.a` 不变。
    WindowsHdrScRgb,
    /// macOS 扩展线性 EDR（`kCGColorSpaceExtendedLinearSRGB`）：`1.0 -> 1.0` 保持 SDR 白点，仅对 `> 1.0` 高光按 `edr_headroom` 软肩压缩。
    MacOsLinearEdr,
    /// Windows 不透明 HDR10 PQ BT.2020（`Rgb10a2Unorm`）：BT.709→BT.2020 矩阵（保留 P3 负通道）→ nits 缩放 → 高光色调映射 → SMPTE ST 2084 PQ OETF，`.a = 1.0`。
    WindowsPqBt2020,
    /// FP16 扩展线性回退至 `Bgra8Unorm` 交换链时的 IEC 61966-2-1 线性→sRGB OETF 编码。
    SrgbFallback,
}

/// 交换链表面的透明合成模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceAlphaMode {
    /// 完全不透明表面。
    #[default]
    Opaque,
    /// 预乘 Alpha 透明合成表面（如 DirectComposition 透明窗口）。
    PreMultiplied,
}

/// 单个窗口表面的完整配置与显示色彩契约。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceConfig {
    /// 表面物理宽度（像素）。
    pub width: u32,
    /// 表面物理高度（像素）。
    pub height: u32,
    /// 后备缓冲纹理格式。
    pub format: TextureFormat,
    /// 表面目标色彩空间。
    pub color_space: ColorSpace,
    /// Windows 显示器高级色彩模式。
    pub windows_color_mode: WindowsColorMode,
    /// Windows SDR 白点亮度（nits，默认 `80.0`）。
    pub sdr_white_level_nits: f32,
    /// macOS 当前屏幕 EDR 高光上限（`>= 1.0`，仅作色调映射/软夹紧上限）。
    pub edr_headroom: f32,
    /// 表面透明合成模式。
    pub alpha_mode: SurfaceAlphaMode,
    /// 表面所在显示器的子像素排布。
    pub subpixel_layout: SubpixelLayout,
    /// 交换链后备缓冲数量（默认 `3`）。
    pub buffer_count: u32,
}

impl SurfaceConfig {
    /// 创建默认的 `LegacySrgb8` 不透明 3 缓冲表面配置。
    #[must_use]
    pub const fn legacy_srgb8(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            format: TextureFormat::Bgra8Unorm,
            color_space: ColorSpace::LegacySrgb8,
            windows_color_mode: WindowsColorMode::Sdr,
            sdr_white_level_nits: 80.0,
            edr_headroom: 1.0,
            alpha_mode: SurfaceAlphaMode::Opaque,
            subpixel_layout: SubpixelLayout::Unknown,
            buffer_count: 3,
        }
    }

    /// 按窗口请求的 [`WindowColorTrack`]、显示模式与硬件色彩空间支持标志确定性解析最终表面配置。
    ///
    /// - `LegacySrgb8` 始终保持 `Bgra8Unorm`；
    /// - `LinearExtendedFp16 { prefer_pq_bt2020: true }` 仅在同时满足不透明、`WindowsColorMode::Hdr`
    ///   与 `PqBt2020` 直接呈现支持时选用 `Rgb10a2Unorm` + `PqBt2020`，透明表面或非 HDR 显示自动回退
    ///   `LinearScRgb`（或 `LinearEdr` / `LegacySrgb8`）。
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn resolve_for_track(
        track: WindowColorTrack,
        width: u32,
        height: u32,
        alpha_mode: SurfaceAlphaMode,
        windows_color_mode: WindowsColorMode,
        sdr_white_level_nits: f32,
        edr_headroom: f32,
        subpixel_layout: SubpixelLayout,
        buffer_count: u32,
        support_flags: ColorSpaceSupportFlags,
    ) -> Self {
        let sdr_nits = if sdr_white_level_nits.is_finite() && sdr_white_level_nits > 0.0 {
            sdr_white_level_nits
        } else {
            80.0
        };
        let headroom = if edr_headroom.is_finite() && edr_headroom >= 1.0 {
            edr_headroom
        } else {
            1.0
        };
        let (format, color_space) = match track {
            WindowColorTrack::LegacySrgb8 => (TextureFormat::Bgra8Unorm, ColorSpace::LegacySrgb8),
            WindowColorTrack::LinearExtendedFp16 { prefer_pq_bt2020 } => {
                let pq_ok = prefer_pq_bt2020
                    && matches!(alpha_mode, SurfaceAlphaMode::Opaque)
                    && matches!(windows_color_mode, WindowsColorMode::Hdr)
                    && support_flags.supports(ColorSpace::PqBt2020);
                if pq_ok {
                    (TextureFormat::Rgb10a2Unorm, ColorSpace::PqBt2020)
                } else if support_flags.supports(ColorSpace::LinearScRgb) {
                    (TextureFormat::Rgba16Float, ColorSpace::LinearScRgb)
                } else if support_flags.supports(ColorSpace::LinearEdr) {
                    (TextureFormat::Rgba16Float, ColorSpace::LinearEdr)
                } else {
                    (TextureFormat::Bgra8Unorm, ColorSpace::LegacySrgb8)
                }
            }
        };
        Self {
            width: width.max(1),
            height: height.max(1),
            format,
            color_space,
            windows_color_mode,
            sdr_white_level_nits: sdr_nits,
            edr_headroom: headroom,
            alpha_mode,
            subpixel_layout,
            buffer_count: buffer_count.max(2),
        }
    }

    /// 检查是否同时满足 `PqBt2020` 输出三重门禁：
    /// 不透明非 Alpha 混合交换链 + `WindowsColorMode::Hdr` + 交换链支持直接呈现。
    #[must_use]
    pub const fn pq_bt2020_eligible(&self, supports_present: bool) -> bool {
        matches!(self.alpha_mode, SurfaceAlphaMode::Opaque)
            && matches!(self.windows_color_mode, WindowsColorMode::Hdr)
            && supports_present
    }

    /// 返回渲染器内部 `PersistentTarget` 的规范工作纹理格式：
    /// 宽色域/HDR 轨统一使用 `Rgba16Float`，`LegacySrgb8` 使用表面自身格式（`Bgra8Unorm`）。
    #[must_use]
    pub const fn working_target_format(&self) -> TextureFormat {
        match self.color_space {
            ColorSpace::LegacySrgb8 => self.format,
            ColorSpace::LinearScRgb | ColorSpace::LinearEdr | ColorSpace::PqBt2020 => {
                TextureFormat::Rgba16Float
            }
        }
    }

    /// 判断本表面从 `PersistentTarget` 呈现到交换链时是否需要经由专用输出 Pass，
    /// 以及对应的精确输出变换模式。
    #[must_use]
    pub const fn output_transform_mode(&self) -> OutputColorTransformMode {
        match self.color_space {
            ColorSpace::LegacySrgb8 => OutputColorTransformMode::Identity,
            ColorSpace::LinearScRgb => match self.windows_color_mode {
                WindowsColorMode::Hdr => OutputColorTransformMode::WindowsHdrScRgb,
                WindowsColorMode::Sdr | WindowsColorMode::WideColorGamutSdr => {
                    OutputColorTransformMode::Identity
                }
            },
            ColorSpace::LinearEdr => OutputColorTransformMode::MacOsLinearEdr,
            ColorSpace::PqBt2020 => OutputColorTransformMode::WindowsPqBt2020,
        }
    }

    /// 是否可直接用 `CopyTextureRegion` 将 `PersistentTarget` 拷贝到交换链，无需着色器输出 Pass。
    #[must_use]
    pub const fn can_direct_copy_present(&self) -> bool {
        matches!(self.color_space, ColorSpace::LegacySrgb8)
            || (matches!(self.color_space, ColorSpace::LinearScRgb)
                && matches!(self.format, TextureFormat::Rgba16Float)
                && matches!(
                    self.windows_color_mode,
                    WindowsColorMode::Sdr | WindowsColorMode::WideColorGamutSdr
                ))
    }

    /// 返回当前表面对应的目标不透明度类别。
    #[must_use]
    pub const fn opacity_class(&self) -> TargetOpacityClass {
        match self.alpha_mode {
            SurfaceAlphaMode::Opaque => TargetOpacityClass::OpaqueScanout,
            SurfaceAlphaMode::PreMultiplied => TargetOpacityClass::AlphaBearing,
        }
    }
}

/// 硬件混合因子。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendFactor {
    /// `0`
    Zero,
    /// `1`
    One,
    /// 源颜色。
    Src,
    /// `1 - 源颜色`
    OneMinusSrc,
    /// 源 Alpha。
    SrcAlpha,
    /// `1 - 源 Alpha`
    OneMinusSrcAlpha,
    /// 目标颜色。
    Dst,
    /// `1 - 目标颜色`
    OneMinusDst,
    /// 目标 Alpha。
    DstAlpha,
    /// `1 - 目标 Alpha`
    OneMinusDstAlpha,
    /// 双源第二颜色输出（`@blend_src(1)`）。
    Src1,
    /// `1 - 双源第二颜色输出`
    OneMinusSrc1,
}

/// 硬件混合运算。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlendOperation {
    /// `src + dst`
    Add,
    /// `src - dst`
    Subtract,
    /// `dst - src`
    ReverseSubtract,
    /// `min(src, dst)`
    Min,
    /// `max(src, dst)`
    Max,
}

/// 颜色或 Alpha 通道的混合参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlendComponent {
    /// 源乘子。
    pub src_factor: BlendFactor,
    /// 目标乘子。
    pub dst_factor: BlendFactor,
    /// 混合算子。
    pub operation: BlendOperation,
}

/// 完整 RGBA 硬件混合状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlendState {
    /// RGB 通道混合参数。
    pub color: BlendComponent,
    /// Alpha 通道混合参数。
    pub alpha: BlendComponent,
}

impl BlendState {
    /// 标准预乘 `SrcOver` 混合态。
    pub const PREMULTIPLIED_SRC_OVER: Self = Self {
        color: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::OneMinusSrcAlpha,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::OneMinusSrcAlpha,
            operation: BlendOperation::Add,
        },
    };

    /// 能量守恒双源 LCD 亚像素文本混合态：
    /// RGB 走 `One + OneMinusSrc1`，Alpha 显式锁定 `Zero / One` 保持不透明目标恒为 `1.0`。
    pub const DUAL_SOURCE_LCD: Self = Self {
        color: BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::OneMinusSrc1,
            operation: BlendOperation::Add,
        },
        alpha: BlendComponent {
            src_factor: BlendFactor::Zero,
            dst_factor: BlendFactor::One,
            operation: BlendOperation::Add,
        },
    };
}

/// 管线高级混合模式声明。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    /// 关闭混合，直接覆写目标。
    #[default]
    Replace,
    /// 预乘 `SrcOver` 混合。
    PremultipliedSrcOver,
    /// 双源 LCD 亚像素文本混合（RGB `One`/`OneMinusSrc1`，Alpha `Zero`/`One`）。
    DualSourceLcd,
    /// 自定义固定功能混合状态。
    Custom(BlendState),
}

impl BlendMode {
    /// 展开为底层固定功能混合状态；`Replace` 返回 `None`。
    #[must_use]
    pub const fn to_blend_state(self) -> Option<BlendState> {
        match self {
            Self::Replace => None,
            Self::PremultipliedSrcOver => Some(BlendState::PREMULTIPLIED_SRC_OVER),
            Self::DualSourceLcd => Some(BlendState::DUAL_SOURCE_LCD),
            Self::Custom(state) => Some(state),
        }
    }
}

/// 颜色写入通道掩码。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ColorWrites(u8);

impl ColorWrites {
    /// 不写入任何通道（如纯深度预通）。
    pub const EMPTY: Self = Self(0);
    /// 仅写 R 通道（如 `R8Unorm` 蒙版累积与裁剪掩码）。
    pub const RED: Self = Self(1 << 0);
    /// G 通道。
    pub const GREEN: Self = Self(1 << 1);
    /// B 通道。
    pub const BLUE: Self = Self(1 << 2);
    /// A 通道。
    pub const ALPHA: Self = Self(1 << 3);
    /// 写入全部 RGBA 通道。
    pub const ALL: Self = Self(0b1111);

    /// 返回是否包含指定通道掩码。
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }
}

impl BitOr for ColorWrites {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

/// 深度比较函数。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompareFunction {
    /// 永不通过。
    Never,
    /// 严格小于（用于 Early-Z 深度预通）。
    Less,
    /// 相等。
    Equal,
    /// 小于等于（用于 Early-Z 主着色通道）。
    LessEqual,
    /// 严格大于。
    Greater,
    /// 不等。
    NotEqual,
    /// 大于等于。
    GreaterEqual,
    /// 恒通过。
    Always,
}

/// 渲染管线深度模板状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DepthStencilState {
    /// 深度附件格式。
    pub format: TextureFormat,
    /// 是否允许写入深度缓冲。
    pub depth_write_enabled: bool,
    /// 深度比较函数。
    pub depth_compare: CompareFunction,
}

/// 纹理过滤模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FilterMode {
    /// 最近邻点采样。
    #[default]
    Nearest,
    /// 硬件双线性/三线性滤波。
    Linear,
}

/// 纹理寻址模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AddressMode {
    /// 边缘夹紧。
    #[default]
    ClampToEdge,
    /// 周期重复。
    Repeat,
    /// 镜像重复。
    MirrorRepeat,
}

/// 非比较采样器描述。
///
/// 类型面刻意不提供比较采样器字段，从编译期维持“零比较采样器”的统一 AOT/采样器堆契约。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SamplerDescriptor<'a> {
    /// 可选调试标签。
    pub label: Option<&'a str>,
    /// U 方向寻址模式。
    pub address_mode_u: AddressMode,
    /// V 方向寻址模式。
    pub address_mode_v: AddressMode,
    /// W 方向寻址模式。
    pub address_mode_w: AddressMode,
    /// 放大过滤模式。
    pub mag_filter: FilterMode,
    /// 缩小过滤模式。
    pub min_filter: FilterMode,
    /// Mipmap 过滤模式。
    pub mipmap_filter: FilterMode,
}
