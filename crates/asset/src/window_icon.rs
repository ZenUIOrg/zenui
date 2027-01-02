//! 跨平台窗口图标与托盘图标资产词表（纯数据，不含平台原生句柄）。

use std::sync::Arc;

use crate::icon::IconGlyph;
use crate::image::{ImageError, MAX_IMAGE_DIMENSION};

/// 一份经过尺寸与长度校验的直通 RGBA8 图标位图（用于原生窗口或托盘图标）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconBitmap {
    width: u16,
    height: u16,
    pixels: Arc<[u8]>,
}

impl IconBitmap {
    /// 由直通 sRGB RGBA8 像素构造位图。
    ///
    /// # Errors
    ///
    /// 宽或高为 0 返回 [`ImageError::ZeroDimension`]；字节长度不等于 `width * height * 4`
    /// 返回 [`ImageError::PixelBufferSize`]。
    pub fn from_rgba8(
        width: u16,
        height: u16,
        pixels: impl Into<Vec<u8>>,
    ) -> Result<Self, ImageError> {
        let w = u32::from(width);
        let h = u32::from(height);
        if w == 0 || h == 0 {
            return Err(ImageError::ZeroDimension {
                width: w,
                height: h,
            });
        }
        if w > MAX_IMAGE_DIMENSION || h > MAX_IMAGE_DIMENSION {
            return Err(ImageError::Oversized {
                width: w,
                height: h,
            });
        }
        let expected = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or(ImageError::Oversized {
                width: w,
                height: h,
            })?;
        let pixels: Vec<u8> = pixels.into();
        if pixels.len() != expected {
            return Err(ImageError::PixelBufferSize {
                expected,
                actual: pixels.len(),
            });
        }
        Ok(Self {
            width,
            height,
            pixels: pixels.into(),
        })
    }

    /// 像素宽度。
    #[must_use]
    pub const fn width(&self) -> u16 {
        self.width
    }

    /// 像素高度。
    #[must_use]
    pub const fn height(&self) -> u16 {
        self.height
    }

    /// 紧凑排列的 RGBA8 像素切片。
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

/// 跨平台原生窗口图标声明（标题栏、任务栏、Alt-Tab）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WindowIcon {
    /// 使用平台默认应用程序图标。
    #[default]
    Default,
    /// 由编译期矢量图标在平台宿主按 DPI 尺寸光栅化生成。
    Glyph(IconGlyph),
    /// 由一组多尺寸位图（如 16/24/32/48/256 px）提供，宿主按目标尺寸选择最贴合项。
    Bitmaps(Arc<[IconBitmap]>),
}

impl WindowIcon {
    /// 由单个 [`IconBitmap`] 构造窗口图标。
    #[must_use]
    pub fn from_bitmap(bitmap: IconBitmap) -> Self {
        Self::Bitmaps(Arc::from([bitmap]))
    }

    /// 由多个不同尺寸的 [`IconBitmap`] 构造窗口图标。
    #[must_use]
    pub fn from_bitmaps(bitmaps: impl IntoIterator<Item = IconBitmap>) -> Self {
        let collected: Vec<IconBitmap> = bitmaps.into_iter().collect();
        if collected.is_empty() {
            Self::Default
        } else {
            Self::Bitmaps(collected.into())
        }
    }

    /// 由编译期矢量图标构造窗口图标。
    #[must_use]
    pub const fn from_glyph(glyph: IconGlyph) -> Self {
        Self::Glyph(glyph)
    }
}

/// 跨平台系统托盘图标资产声明。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TrayIconAsset {
    /// 由编译期矢量图标按托盘 DPI 尺寸光栅化生成。
    Glyph(IconGlyph),
    /// 使用指定 RGBA8 位图。
    Bitmap(IconBitmap),
}
