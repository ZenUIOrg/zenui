//! 2D 图像资产词表：16 B [`ImageHandle`]、[`ImageInfo`]、[`ImageAsset`] 与版本化 [`ImageRegistry`]。

use std::error::Error;
use std::fmt;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// 图像的最大边长；与 16 B [`ImageHandle`] 及外部纹理绑定的 `u16` 尺寸一致。
pub const MAX_IMAGE_DIMENSION: u32 = u16::MAX as u32;

/// 像素通道顺序。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// 8 位 RGBA 通道，按 R、G、B、A 排列。
    Rgba8,
    /// 8 位 BGRA 通道，按 B、G、R、A 排列。
    Bgra8,
    /// 8 位 RGB，没有 alpha 通道；构造资产时显式拒绝。
    Rgb8,
}

impl ImageFormat {
    /// 每个像素的字节数。
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8 | Self::Bgra8 => 4,
            Self::Rgb8 => 3,
        }
    }

    /// 是否自带 alpha 通道。
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        !matches!(self, Self::Rgb8)
    }
}

/// 解码后像素的颜色空间。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageColorSpace {
    /// sRGB 编码的 8 位通道。
    Srgb,
    /// Display P3；需调用方先行转换，当前不受支持。
    DisplayP3,
    /// 线性 sRGB；需调用方先行转换，当前不受支持。
    LinearSrgb,
}

/// 像素 alpha 的存储约定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageAlphaMode {
    /// 直通 alpha（未预乘）。
    Straight,
    /// 预乘 alpha。
    Premultiplied,
}

/// 一份源像素的尺寸与格式描述。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageInfo {
    width: u32,
    height: u32,
    format: ImageFormat,
    color_space: ImageColorSpace,
    alpha: ImageAlphaMode,
}

impl ImageInfo {
    /// 以 RGBA8、sRGB、直通 alpha 的约定描述一张 `width × height` 的图像。
    ///
    /// # Errors
    ///
    /// 宽或高为 0 时返回 [`ImageError::ZeroDimension`]；超过 [`MAX_IMAGE_DIMENSION`]
    /// 时返回 [`ImageError::Oversized`]。
    pub fn new(width: u32, height: u32) -> Result<Self, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::ZeroDimension { width, height });
        }
        if width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
            return Err(ImageError::Oversized { width, height });
        }
        Ok(Self {
            width,
            height,
            format: ImageFormat::Rgba8,
            color_space: ImageColorSpace::Srgb,
            alpha: ImageAlphaMode::Straight,
        })
    }

    /// 源像素的通道顺序。
    #[must_use]
    pub const fn with_format(mut self, format: ImageFormat) -> Self {
        self.format = format;
        self
    }

    /// 源像素的颜色空间。
    #[must_use]
    pub const fn with_color_space(mut self, color_space: ImageColorSpace) -> Self {
        self.color_space = color_space;
        self
    }

    /// 源像素的 alpha 存储约定。
    #[must_use]
    pub const fn with_alpha(mut self, alpha: ImageAlphaMode) -> Self {
        self.alpha = alpha;
        self
    }

    /// 像素宽度。
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 像素高度。
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 源像素的通道顺序。
    #[must_use]
    pub const fn format(self) -> ImageFormat {
        self.format
    }

    /// 源像素的颜色空间。
    #[must_use]
    pub const fn color_space(self) -> ImageColorSpace {
        self.color_space
    }

    /// 源像素的 alpha 存储约定。
    #[must_use]
    pub const fn alpha(self) -> ImageAlphaMode {
        self.alpha
    }
}

/// 打包在 16 B [`ImageHandle`] 中的格式、颜色空间、alpha、透明度与 mipmap 资格标记。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ImageHandleFlags(pub u32);

impl ImageHandleFlags {
    const FORMAT_SHIFT: u32 = 0;
    const FORMAT_MASK: u32 = 0b11;
    const COLOR_SPACE_SHIFT: u32 = 2;
    const COLOR_SPACE_MASK: u32 = 0b11;
    const ALPHA_PREMUL_BIT: u32 = 1 << 4;
    /// 图像至少包含一个 `alpha < 255` 的像素。
    pub const HAS_TRANSPARENCY: u32 = 1 << 5;
    /// 图像最大边长大于 1，可生成 GPU mipmap 链。
    pub const MIP_ELIGIBLE: u32 = 1 << 6;

    #[must_use]
    const fn pack(
        format: ImageFormat,
        color_space: ImageColorSpace,
        alpha: ImageAlphaMode,
        transparent: bool,
        mip_eligible: bool,
    ) -> Self {
        let fmt_bits = match format {
            ImageFormat::Rgba8 => 0_u32,
            ImageFormat::Bgra8 => 1_u32,
            ImageFormat::Rgb8 => 2_u32,
        };
        let cs_bits = match color_space {
            ImageColorSpace::Srgb => 0_u32,
            ImageColorSpace::DisplayP3 => 1_u32,
            ImageColorSpace::LinearSrgb => 2_u32,
        };
        let mut bits = (fmt_bits << Self::FORMAT_SHIFT) | (cs_bits << Self::COLOR_SPACE_SHIFT);
        if matches!(alpha, ImageAlphaMode::Premultiplied) {
            bits |= Self::ALPHA_PREMUL_BIT;
        }
        if transparent {
            bits |= Self::HAS_TRANSPARENCY;
        }
        if mip_eligible {
            bits |= Self::MIP_ELIGIBLE;
        }
        Self(bits)
    }

    /// 解包通道顺序。
    #[must_use]
    pub const fn format(self) -> ImageFormat {
        match (self.0 >> Self::FORMAT_SHIFT) & Self::FORMAT_MASK {
            1 => ImageFormat::Bgra8,
            2 => ImageFormat::Rgb8,
            _ => ImageFormat::Rgba8,
        }
    }

    /// 解包颜色空间。
    #[must_use]
    pub const fn color_space(self) -> ImageColorSpace {
        match (self.0 >> Self::COLOR_SPACE_SHIFT) & Self::COLOR_SPACE_MASK {
            1 => ImageColorSpace::DisplayP3,
            2 => ImageColorSpace::LinearSrgb,
            _ => ImageColorSpace::Srgb,
        }
    }

    /// 解包 alpha 约定。
    #[must_use]
    pub const fn alpha(self) -> ImageAlphaMode {
        if (self.0 & Self::ALPHA_PREMUL_BIT) != 0 {
            ImageAlphaMode::Premultiplied
        } else {
            ImageAlphaMode::Straight
        }
    }

    /// 是否含非不透明像素。
    #[must_use]
    pub const fn has_transparency(self) -> bool {
        (self.0 & Self::HAS_TRANSPARENCY) != 0
    }

    /// 是否具备 mipmap 生成资格。
    #[must_use]
    pub const fn mip_eligible(self) -> bool {
        (self.0 & Self::MIP_ELIGIBLE) != 0
    }
}

/// 16 B `Copy` 图像身份与打包元数据句柄（`MAX_IMAGE_DIMENSION == u16::MAX`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageHandle {
    id: NonZeroU64,
    width: u16,
    height: u16,
    flags: ImageHandleFlags,
}

const _: () = assert!(std::mem::size_of::<ImageHandle>() == 16);

impl ImageHandle {
    /// 内容身份；同一份 [`ImageAsset`] 的所有克隆共享它。
    #[must_use]
    pub const fn id(self) -> u64 {
        self.id.get()
    }

    /// 非零内容身份。
    #[must_use]
    pub const fn non_zero_id(self) -> NonZeroU64 {
        self.id
    }

    /// 解码后的尺寸、格式、颜色空间与 alpha 约定。
    #[must_use]
    pub const fn info(self) -> ImageInfo {
        ImageInfo {
            width: self.width as u32,
            height: self.height as u32,
            format: self.flags.format(),
            color_space: self.flags.color_space(),
            alpha: self.flags.alpha(),
        }
    }

    /// 像素宽度。
    #[must_use]
    pub const fn width(self) -> u32 {
        self.width as u32
    }

    /// 像素高度。
    #[must_use]
    pub const fn height(self) -> u32 {
        self.height as u32
    }

    /// 规范化后的通道顺序。
    #[must_use]
    pub const fn format(self) -> ImageFormat {
        self.flags.format()
    }

    /// 规范化后的颜色空间。
    #[must_use]
    pub const fn color_space(self) -> ImageColorSpace {
        self.flags.color_space()
    }

    /// 规范化后的 alpha 约定。
    #[must_use]
    pub const fn alpha(self) -> ImageAlphaMode {
        self.flags.alpha()
    }

    /// 打包元数据位标记。
    #[must_use]
    pub const fn flags(self) -> ImageHandleFlags {
        self.flags
    }

    /// 是否含非不透明像素。
    #[must_use]
    pub const fn has_transparency(self) -> bool {
        self.flags.has_transparency()
    }

    /// 是否具备 GPU mipmap 生成资格。
    #[must_use]
    pub const fn mip_eligible(self) -> bool {
        self.flags.mip_eligible()
    }
}

/// 一份不可变的已解码图像内容（RGBA8、sRGB、预乘 alpha，`Arc<[u8]>` 共享）。
#[derive(Clone)]
pub struct ImageAsset {
    handle: ImageHandle,
    pixels: Arc<[u8]>,
}

impl PartialEq for ImageAsset {
    fn eq(&self, other: &Self) -> bool {
        self.handle == other.handle
    }
}

impl Eq for ImageAsset {}

impl fmt::Debug for ImageAsset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImageAsset")
            .field("handle", &self.handle)
            .field("bytes", &self.pixels.len())
            .field("transparent", &self.has_transparency())
            .finish()
    }
}

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

impl ImageAsset {
    /// 校验并规范化一份像素缓冲（RGBA8、sRGB、预乘 alpha）。
    ///
    /// # Errors
    ///
    /// 无 alpha 通道的格式、非 sRGB 颜色空间、长度不符的缓冲，或声称预乘但存在
    /// `通道 > alpha` 的像素都会返回 [`ImageError`]。
    pub fn from_pixels(info: ImageInfo, pixels: impl Into<Vec<u8>>) -> Result<Self, ImageError> {
        if !info.format.has_alpha() {
            return Err(ImageError::UnsupportedFormat {
                format: info.format,
            });
        }
        if info.color_space != ImageColorSpace::Srgb {
            return Err(ImageError::UnsupportedColorSpace {
                color_space: info.color_space,
            });
        }
        let expected = (info.width as usize)
            .checked_mul(info.height as usize)
            .and_then(|count| count.checked_mul(4))
            .ok_or(ImageError::Oversized {
                width: info.width,
                height: info.height,
            })?;
        let mut pixels = pixels.into();
        if pixels.len() != expected {
            return Err(ImageError::PixelBufferSize {
                expected,
                actual: pixels.len(),
            });
        }
        if info.format == ImageFormat::Bgra8 {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        let mut transparent = false;
        if info.alpha == ImageAlphaMode::Premultiplied {
            // 单遍只读扫描：零写回，供 WIC 32bppPRGBA 零额外转换快路径复用。
            for (index, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let alpha = pixel[3];
                if alpha != 255 {
                    transparent = true;
                }
                if pixel[0] > alpha || pixel[1] > alpha || pixel[2] > alpha {
                    return Err(ImageError::InvalidPremultipliedAlpha { pixel: index });
                }
            }
        } else {
            for pixel in pixels.as_chunks_mut::<4>().0.iter_mut() {
                let alpha = pixel[3];
                if alpha != 255 {
                    transparent = true;
                }
                pixel[0] = premultiply(pixel[0], alpha);
                pixel[1] = premultiply(pixel[1], alpha);
                pixel[2] = premultiply(pixel[2], alpha);
            }
        }
        let raw_id = NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed);
        let id = NonZeroU64::new(raw_id).unwrap_or(NonZeroU64::MIN);
        let mip_eligible = info.width > 1 || info.height > 1;
        let handle = ImageHandle {
            id,
            width: info.width as u16,
            height: info.height as u16,
            flags: ImageHandleFlags::pack(
                ImageFormat::Rgba8,
                ImageColorSpace::Srgb,
                ImageAlphaMode::Premultiplied,
                transparent,
                mip_eligible,
            ),
        };
        Ok(Self {
            handle,
            pixels: pixels.into(),
        })
    }

    /// 内容的 16 B Copy 身份与打包元数据。
    #[must_use]
    pub const fn handle(&self) -> ImageHandle {
        self.handle
    }

    /// 规范化后的像素：RGBA8、sRGB、预乘 alpha，行紧凑排列。
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// 像素宽度。
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.handle.width()
    }

    /// 像素高度。
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.handle.height()
    }

    /// 是否含有非不透明像素。
    #[must_use]
    pub const fn has_transparency(&self) -> bool {
        self.handle.has_transparency()
    }
}

/// 图像资产的构造错误；没有静默回退。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// 宽或高为 0。
    ZeroDimension {
        /// 声明的宽度。
        width: u32,
        /// 声明的高度。
        height: u32,
    },
    /// 宽或高超过 [`MAX_IMAGE_DIMENSION`]。
    Oversized {
        /// 声明的宽度。
        width: u32,
        /// 声明的高度。
        height: u32,
    },
    /// 源格式没有 alpha 通道。
    UnsupportedFormat {
        /// 被拒绝的格式。
        format: ImageFormat,
    },
    /// 颜色空间不受支持；像素必须先转换到 sRGB。
    UnsupportedColorSpace {
        /// 被拒绝的颜色空间。
        color_space: ImageColorSpace,
    },
    /// 像素缓冲长度不是 `width × height × 4`。
    PixelBufferSize {
        /// 期望的字节数。
        expected: usize,
        /// 实际提供的字节数。
        actual: usize,
    },
    /// 声称预乘 alpha，但某个像素的通道大于 alpha。
    InvalidPremultipliedAlpha {
        /// 像素下标（从 0 开始，按行优先）。
        pixel: usize,
    },
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ZeroDimension { width, height } => {
                write!(f, "image dimensions must be non-zero, got {width}x{height}")
            }
            Self::Oversized { width, height } => write!(
                f,
                "image dimensions {width}x{height} exceed the maximum {MAX_IMAGE_DIMENSION}"
            ),
            Self::UnsupportedFormat { format } => {
                write!(f, "image format {format:?} has no alpha channel")
            }
            Self::UnsupportedColorSpace { color_space } => write!(
                f,
                "image color space {color_space:?} is not converted to sRGB"
            ),
            Self::PixelBufferSize { expected, actual } => write!(
                f,
                "image pixel buffer has {actual} bytes, expected {expected}"
            ),
            Self::InvalidPremultipliedAlpha { pixel } => write!(
                f,
                "pixel {pixel} claims premultiplied alpha but a channel exceeds alpha"
            ),
        }
    }
}

impl Error for ImageError {}

#[inline]
fn premultiply(channel: u8, alpha: u8) -> u8 {
    let product = u16::from(channel) * u16::from(alpha);
    ((product + 127) / 255) as u8
}

static NEXT_IMAGE_REGISTRY_VERSION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug)]
struct ImageRegistryInner {
    version: u64,
    entries: Vec<(String, ImageAsset)>,
}

/// 版本化应用图像登记表（`Arc` 共享，O(1) 克隆，每次写入单调递增 [`Self::version`]）。
#[derive(Clone, Debug, Default)]
pub struct ImageRegistry {
    inner: Option<Arc<ImageRegistryInner>>,
}

impl PartialEq for ImageRegistry {
    fn eq(&self, other: &Self) -> bool {
        match (&self.inner, &other.inner) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                Arc::ptr_eq(a, b) || (a.version == b.version) || (a.entries == b.entries)
            }
            (Some(a), None) => a.entries.is_empty(),
            (None, Some(b)) => b.entries.is_empty(),
        }
    }
}

impl Eq for ImageRegistry {}

impl ImageRegistry {
    /// 空登记表（零堆分配，`version() == 0`）。
    #[must_use]
    pub const fn new() -> Self {
        Self { inner: None }
    }

    /// 每次写入单调递增的变更代际号，供场景缓存与保留树做 O(1) 增量判定。
    #[must_use]
    pub fn version(&self) -> u64 {
        self.inner.as_ref().map_or(0, |inner| inner.version)
    }

    /// 登记一个图像并返回登记表，便于链式构造。
    #[must_use]
    pub fn with(mut self, name: impl Into<String>, image: ImageAsset) -> Self {
        self.register(name, image);
        self
    }

    /// 登记或原地替换一个图像，并推进 [`Self::version`]。
    pub fn register(&mut self, name: impl Into<String>, image: ImageAsset) {
        let name = name.into();
        let version = NEXT_IMAGE_REGISTRY_VERSION.fetch_add(1, Ordering::Relaxed);
        let inner = self.inner.get_or_insert_with(|| {
            Arc::new(ImageRegistryInner {
                version,
                entries: Vec::new(),
            })
        });
        let mutable = Arc::make_mut(inner);
        mutable.version = version;
        if let Some(entry) = mutable.entries.iter_mut().find(|entry| entry.0 == name) {
            entry.1 = image;
        } else {
            mutable.entries.push((name, image));
        }
    }

    /// 移除指定名称的图像；命中时推进 [`Self::version`] 并返回旧资产。
    pub fn remove(&mut self, name: &str) -> Option<ImageAsset> {
        let pos = self
            .inner
            .as_ref()?
            .entries
            .iter()
            .position(|entry| entry.0 == name)?;
        let version = NEXT_IMAGE_REGISTRY_VERSION.fetch_add(1, Ordering::Relaxed);
        let mutable = Arc::make_mut(self.inner.as_mut()?);
        mutable.version = version;
        Some(mutable.entries.remove(pos).1)
    }

    /// 按名称查找图像。
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&ImageAsset> {
        self.inner
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry.0 == name)
            .map(|entry| &entry.1)
    }

    /// 按内容身份查找图像。
    #[must_use]
    pub fn get_by_handle_id(&self, id: u64) -> Option<&ImageAsset> {
        self.inner
            .as_ref()?
            .entries
            .iter()
            .find(|entry| entry.1.handle().id() == id)
            .map(|entry| &entry.1)
    }

    /// 已登记的名称，按登记顺序。
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.inner
            .as_deref()
            .map(|inner| inner.entries.as_slice())
            .unwrap_or(&[])
            .iter()
            .map(|entry| entry.0.as_str())
    }

    /// 已登记的图像数量。
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.as_ref().map_or(0, |inner| inner.entries.len())
    }

    /// 是否没有登记任何图像。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
