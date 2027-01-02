//! 2D 图像内容叶：复用 `zenui-asset` 的像素/句柄/注册表词表，并在场景层提供放置几何。
//!
//! 图像在平台/资源边界解码为规范化像素：RGBA8、sRGB、**预乘 alpha**。场景
//! 只携带 [`ImageHandle`] 的 16 B Copy 描述与共享像素；GPU 纹理 attachment 由
//! 渲染器按设备代际创建，不在内容 handle 里。

use zenui_style::{Direction, ImageAlignX, ImageAlignY, ObjectFit};

pub use zenui_asset::{
    ImageAlphaMode, ImageAsset, ImageColorSpace, ImageError, ImageFormat, ImageHandle,
    ImageHandleFlags, ImageInfo, ImageRegistry, MAX_IMAGE_DIMENSION,
};

use crate::layout::geometry::{Point, Rect};

/// 一个元素解析出的图像内容：资产（若有）与占位标记。
///
/// `invalid` 状态或缺失的 `name`/`handle` 产生占位：仍保留资产的固有尺寸供布局使用，
/// 但不绘制像素。未知选择器是构建错误，不进入这里。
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

    pub(crate) const fn is_placeholder(&self) -> bool {
        self.placeholder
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
