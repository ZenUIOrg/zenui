//! 2D 图像内容叶：解码后的像素、内容描述、注册表与放置几何。
//!
//! 图像在平台/资源边界解码为规范化像素：RGBA8、sRGB、**预乘 alpha**。场景
//! 只携带 [`ImageHandle`] 的 Copy 描述与共享像素；GPU 纹理 attachment 由
//! 渲染器按设备代际创建，不在内容 handle 里。[`ImageHandle`] 是每次资产构造
//! 的稳定身份，尺寸、格式、颜色空间与 alpha 约定随它一起发布；`image` 叶
//! 节点通过注册表名称解析到它。
//!
//! 颜色空间只有 sRGB 可以进入绘制：其他颜色空间的像素必须先由调用方转换；
//! 直接构造会返回 [`ImageError::UnsupportedColorSpace`]，不会把不同颜色空间
//! 的字节隐式混用。没有 alpha 通道的格式同样会被拒绝，而不是静默补 255。

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use zenui_style::{Direction, ImageAlignX, ImageAlignY, ObjectFit};

use crate::layout::geometry::{Point, Rect};

/// 图像的最大边长；与 vello 外部纹理绑定的 `u16` 尺寸一致。
pub const MAX_IMAGE_DIMENSION: u32 = u16::MAX as u32;

/// 像素通道顺序。
///
/// [`ImageFormat::Rgb8`] 没有 alpha 通道，构造 [`ImageAsset`] 时会显式拒绝；
/// 它保留在词表里，让“源图缺少 alpha”成为可诊断的输入，而不是猜测。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    /// 8 位 RGBA 通道，按 R、G、B、A 排列。
    Rgba8,
    /// 8 位 BGRA 通道，按 B、G、R、A 排列（WIC 常见布局）。
    Bgra8,
    /// 8 位 RGB，没有 alpha 通道；不受支持。
    Rgb8,
}

impl ImageFormat {
    /// 每个像素的字节数。
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8 | Self::Bgra8 => 4,
            Self::Rgb8 => 3,
        }
    }

    /// 是否自带 alpha 通道。
    pub const fn has_alpha(self) -> bool {
        !matches!(self, Self::Rgb8)
    }
}

/// 解码后像素的颜色空间。
///
/// 只有 [`ImageColorSpace::Srgb`] 能进入绘制。其它取值是显式输入，用于在
/// 构造时报 [`ImageError::UnsupportedColorSpace`]，防止把不同颜色空间的
/// 字节当作 sRGB 静默混用。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageColorSpace {
    /// sRGB 编码的 8 位通道。
    Srgb,
    /// Display P3；需要调用方先行转换，当前不受支持。
    DisplayP3,
    /// 线性 sRGB；需要调用方先行转换，当前不受支持。
    LinearSrgb,
}

/// 像素 alpha 的存储约定。
///
/// [`ImageAlphaMode::Straight`] 在构造资产时按“四舍五入、结果不超过 alpha”
/// 的规则预乘；[`ImageAlphaMode::Premultiplied`] 会校验每个通道 `<= alpha`，
/// 不满足时返回 [`ImageError::InvalidPremultipliedAlpha`]。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageAlphaMode {
    /// 直通 alpha（未预乘）。
    Straight,
    /// 预乘 alpha。
    Premultiplied,
}

/// 一份源像素的尺寸与格式描述。
///
/// 构造只校验尺寸；格式、颜色空间与 alpha 在 [`ImageAsset::from_pixels`]
/// 调用时校验并规范化。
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
    /// 宽或高为 0 时返回 [`ImageError::ZeroDimension`]；超过
    /// [`MAX_IMAGE_DIMENSION`] 时返回 [`ImageError::Oversized`]。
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
    pub const fn width(self) -> u32 {
        self.width
    }

    /// 像素高度。
    pub const fn height(self) -> u32 {
        self.height
    }

    /// 源像素的通道顺序。
    pub const fn format(self) -> ImageFormat {
        self.format
    }

    /// 源像素的颜色空间。
    pub const fn color_space(self) -> ImageColorSpace {
        self.color_space
    }

    /// 源像素的 alpha 存储约定。
    pub const fn alpha(self) -> ImageAlphaMode {
        self.alpha
    }
}

/// 一份不可变的已解码图像内容。
///
/// 像素在构造时规范化为 RGBA8、sRGB、预乘 alpha；克隆共享同一份像素。
/// [`ImageAsset`] 的相等性只看内容身份（[`ImageHandle`]），不逐字节比较，
/// 因此可以进入绘制记录与场景缓存。
#[derive(Clone)]
pub struct ImageAsset {
    handle: ImageHandle,
    pixels: Arc<[u8]>,
    transparent: bool,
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
            .field("transparent", &self.transparent)
            .finish()
    }
}

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

impl ImageAsset {
    /// 校验并规范化一份像素缓冲。
    ///
    /// 缓冲必须恰好是 `width × height × 4` 字节；[`ImageFormat::Bgra8`] 会
    /// 交换红蓝通道，直通 alpha 会预乘。返回的资产始终是 RGBA8、预乘 alpha；
    /// [`Self::handle`] 的格式与 alpha 也报告规范化后的约定。
    ///
    /// # Errors
    ///
    /// 无 alpha 通道的格式、非 sRGB 颜色空间、长度不符的缓冲，以及声称预乘
    /// 但存在 `通道 > alpha` 的像素都会返回 [`ImageError`]。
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
            .and_then(|pixels| pixels.checked_mul(4))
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
        for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let alpha = pixel[3];
            if alpha != 255 {
                transparent = true;
            }
            if info.alpha == ImageAlphaMode::Straight {
                pixel[0] = premultiply(pixel[0], alpha);
                pixel[1] = premultiply(pixel[1], alpha);
                pixel[2] = premultiply(pixel[2], alpha);
            } else if pixel[0] > alpha || pixel[1] > alpha || pixel[2] > alpha {
                return Err(ImageError::InvalidPremultipliedAlpha { pixel: index });
            }
        }
        let id = NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed);
        let handle = ImageHandle {
            id,
            info: ImageInfo {
                width: info.width,
                height: info.height,
                format: ImageFormat::Rgba8,
                color_space: ImageColorSpace::Srgb,
                alpha: ImageAlphaMode::Premultiplied,
            },
        };
        Ok(Self {
            handle,
            pixels: pixels.into(),
            transparent,
        })
    }

    /// 内容的 Copy 身份与描述。
    pub const fn handle(&self) -> ImageHandle {
        self.handle
    }

    /// 规范化后的像素：RGBA8、sRGB、预乘 alpha，行紧凑排列。
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// 像素宽度。
    pub const fn width(&self) -> u32 {
        self.handle.info.width
    }

    /// 像素高度。
    pub const fn height(&self) -> u32 {
        self.handle.info.height
    }

    /// 是否含有非不透明像素；GPU 采样把它作为透明度提示。
    pub const fn has_transparency(&self) -> bool {
        self.transparent
    }
}

/// 规范化像素的通道顺序、颜色空间与 alpha 约定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ImageHandle {
    id: u64,
    info: ImageInfo,
}

impl ImageHandle {
    /// 内容身份；同一份 [`ImageAsset`] 的所有克隆共享它。
    pub const fn id(self) -> u64 {
        self.id
    }

    /// 解码后的尺寸、格式、颜色空间与 alpha 约定。
    pub const fn info(self) -> ImageInfo {
        self.info
    }

    /// 像素宽度。
    pub const fn width(self) -> u32 {
        self.info.width
    }

    /// 像素高度。
    pub const fn height(self) -> u32 {
        self.info.height
    }

    /// 规范化后的通道顺序。
    pub const fn format(self) -> ImageFormat {
        self.info.format
    }

    /// 规范化后的颜色空间。
    pub const fn color_space(self) -> ImageColorSpace {
        self.info.color_space
    }

    /// 规范化后的 alpha 约定。
    pub const fn alpha(self) -> ImageAlphaMode {
        self.info.alpha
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
            Self::UnsupportedColorSpace { color_space } => {
                write!(
                    f,
                    "image color space {color_space:?} is not converted to sRGB"
                )
            }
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

fn premultiply(channel: u8, alpha: u8) -> u8 {
    let product = u16::from(channel) * u16::from(alpha);
    ((product + 127) / 255) as u8
}

/// 按稳定名称登记应用提供的图像。
///
/// 登记项是环境输入：场景构建时按 `name` 解析；替换同名项使用后登记的资产
/// 并推进它自己的内容身份。空名称不会被任何 `image` 元素选中。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageRegistry {
    entries: Vec<(String, ImageAsset)>,
}

impl ImageRegistry {
    /// 空登记表。
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 登记一个图像并返回登记表，便于链式构造。
    pub fn with(mut self, name: impl Into<String>, image: ImageAsset) -> Self {
        self.register(name, image);
        self
    }

    /// 登记或替换一个图像；同名条目原位更新。
    pub fn register(&mut self, name: impl Into<String>, image: ImageAsset) {
        let name = name.into();
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.0 == name) {
            entry.1 = image;
        } else {
            self.entries.push((name, image));
        }
    }

    /// 按名称查找图像。
    pub fn get(&self, name: &str) -> Option<&ImageAsset> {
        self.entries
            .iter()
            .find(|entry| entry.0 == name)
            .map(|entry| &entry.1)
    }

    /// 按内容身份查找图像。
    ///
    /// `image` 元素的 `handle` 属性携带的正是这个数值；同名替换后旧身份
    /// 不再命中。身份只是一份 Copy 描述，不暴露像素或平台句柄。
    pub fn get_by_handle_id(&self, id: u64) -> Option<&ImageAsset> {
        self.entries
            .iter()
            .find(|entry| entry.1.handle().id() == id)
            .map(|entry| &entry.1)
    }

    /// 已登记的名称，按登记顺序。
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().map(|entry| entry.0.as_str())
    }

    /// 已登记的图像数量。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否没有登记任何图像。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 一个元素解析出的图像内容：资产（若有）与占位标记。
///
/// `invalid` 状态或缺失的 `name` 产生占位：仍保留资产的固有尺寸供布局使用，
/// 但不绘制像素。未知的 `name` 是构建错误，不进入这里。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedImage {
    asset: Option<ImageAsset>,
    placeholder: bool,
}

impl ResolvedImage {
    pub(crate) fn ready(asset: ImageAsset) -> Self {
        Self {
            asset: Some(asset),
            placeholder: false,
        }
    }

    pub(crate) fn placeholder(asset: Option<ImageAsset>) -> Self {
        Self {
            asset,
            placeholder: true,
        }
    }

    pub(crate) const fn size(&self) -> Option<(u32, u32)> {
        match &self.asset {
            Some(asset) => Some((asset.width(), asset.height())),
            None => None,
        }
    }
}

/// 一个已放置的图像叶节点：内容盒、目标矩形与适配/对齐输入。
///
/// `content_rect()` 是元素去掉边框与内边距后的内容盒，绘制裁剪到它；
/// `rect()` 是按 [`ObjectFit`](zenui_style::ObjectFit) 缩放后的目标矩形，
/// `cover` 或 `none` 时可能超出内容盒。两个矩形都与所在场景元素使用同一
/// 坐标系（公开场景元素已按滚动偏移平移）。
#[derive(Clone, Debug, PartialEq)]
pub struct ImageElement {
    asset: Option<ImageAsset>,
    placeholder: bool,
    content: Rect,
    rect: Rect,
    fit: ObjectFit,
    align_x: ImageAlignX,
    align_y: ImageAlignY,
}

impl ImageElement {
    pub(crate) fn new(
        resolved: &ResolvedImage,
        content: Rect,
        fit: ObjectFit,
        align_x: ImageAlignX,
        align_y: ImageAlignY,
        direction: Direction,
    ) -> Self {
        let rect = match resolved.asset.as_ref() {
            Some(asset) if !resolved.placeholder => place(
                asset.width(),
                asset.height(),
                content,
                fit,
                align_x,
                align_y,
                direction,
            ),
            _ => content,
        };
        Self {
            asset: resolved.asset.clone(),
            placeholder: resolved.placeholder,
            content,
            rect,
            fit,
            align_x,
            align_y,
        }
    }

    /// 内容身份；占位没有内容时为 `None`。
    pub fn handle(&self) -> Option<ImageHandle> {
        self.asset.as_ref().map(ImageAsset::handle)
    }

    /// 解析出的资产；占位仍可能携带资产用于尺寸，但不会绘制像素。
    pub fn asset(&self) -> Option<&ImageAsset> {
        self.asset.as_ref()
    }

    /// 是否绘制占位而不是像素。
    pub const fn is_placeholder(&self) -> bool {
        self.placeholder
    }

    /// 内容盒；绘制裁剪到它，圆角取自元素样式。
    pub const fn content_rect(&self) -> Rect {
        self.content
    }

    /// 适配后的目标矩形；可能超出内容盒。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// 适配方式。
    pub const fn fit(&self) -> ObjectFit {
        self.fit
    }

    /// 水平放置。
    pub const fn align_x(&self) -> ImageAlignX {
        self.align_x
    }

    /// 垂直放置。
    pub const fn align_y(&self) -> ImageAlignY {
        self.align_y
    }

    pub(crate) fn translated(mut self, translation: Point) -> Self {
        self.content = translate(self.content, translation);
        self.rect = translate(self.rect, translation);
        self
    }
}

fn translate(rect: Rect, translation: Point) -> Rect {
    Rect::new(
        rect.x + translation.x,
        rect.y + translation.y,
        rect.width,
        rect.height,
    )
}

/// 把 `pixel_width × pixel_height` 的图像按 fit/对齐放进内容盒。
///
/// 一个图像像素按一个逻辑像素解释；DPI 缩放发生在绘制阶段。`cover` 与
/// `none` 的目标矩形可以超出内容盒，调用方负责裁剪。
fn place(
    pixel_width: u32,
    pixel_height: u32,
    content: Rect,
    fit: ObjectFit,
    align_x: ImageAlignX,
    align_y: ImageAlignY,
    direction: Direction,
) -> Rect {
    let (image_width, image_height) = (pixel_width as f32, pixel_height as f32);
    let (scale_x, scale_y) = match fit {
        ObjectFit::Fill => (content.width / image_width, content.height / image_height),
        ObjectFit::Contain => {
            let scale = (content.width / image_width).min(content.height / image_height);
            (scale, scale)
        }
        ObjectFit::Cover => {
            let scale = (content.width / image_width).max(content.height / image_height);
            (scale, scale)
        }
        ObjectFit::None => (1.0, 1.0),
        ObjectFit::ScaleDown => {
            let scale = (content.width / image_width)
                .min(content.height / image_height)
                .min(1.0);
            (scale, scale)
        }
    };
    let width = image_width * scale_x;
    let height = image_height * scale_y;
    let x = content.x + (content.width - width) * align_factor_x(align_x, direction);
    let y = content.y + (content.height - height) * align_factor_y(align_y);
    Rect::new(x, y, width, height)
}

fn align_factor_x(align: ImageAlignX, direction: Direction) -> f32 {
    match align {
        ImageAlignX::Start => {
            if direction.is_ltr() {
                0.0
            } else {
                1.0
            }
        }
        ImageAlignX::End => {
            if direction.is_ltr() {
                1.0
            } else {
                0.0
            }
        }
        ImageAlignX::Left => 0.0,
        ImageAlignX::Right => 1.0,
        ImageAlignX::Center => 0.5,
    }
}

fn align_factor_y(align: ImageAlignY) -> f32 {
    match align {
        ImageAlignY::Start => 0.0,
        ImageAlignY::Center => 0.5,
        ImageAlignY::End => 1.0,
    }
}

#[cfg(test)]
mod tests;
