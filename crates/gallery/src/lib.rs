//! ZenUI 可见交互 gallery。
//!
//! `zenui-gallery` 不是公共 SDK crate：它以文档站式侧栏、全语义 shadcn token 与
//! 顶栏实时全局开关（Light/Dark、LTR/RTL、Text Scale 100%/125%/150%）承载真实可渲染、
//! 可点击验证的组件与基础能力页面，随后续组件交付逐页扩展。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

mod app;
mod pages;
#[cfg(test)]
mod tests;

use zenui::asset::IconGlyph;
use zenui_render::{IconRegistry, ImageAlphaMode, ImageAsset, ImageInfo, ImageRegistry};

pub use app::{
    GALLERY_WINDOW, GalleryApp, GalleryLaunchOptions, open_gallery_window, open_gallery_window_with,
};
pub use pages::{Page, PageSection};

/// Gallery 自定义图标注册名。
pub const CUSTOM_MARK_ICON: &str = "app-mark";

/// Gallery 自定义图标（`app-mark`）的 SVG 2 路径定义（供检查器显示路径计数）。
pub const CUSTOM_MARK_PATHS: [&str; 3] = ["M12 2L22 20H2Z", "M12 9v5", "M12 17h.01"];

/// 编译期 `icon_svg!` 生成的自定义矢量图标常量（零运行期 XML 解析开销）。
pub const CUSTOM_MARK_GLYPH: IconGlyph = zenui::icon_svg!(
    name = "app-mark";
    r#"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2L22 20H2Z"/><path d="M12 9v5"/><path d="M12 17h.01"/></svg>"#
);

/// 构造 gallery 使用的自定义 [`IconRegistry`]（登记 `app-mark` 主题覆盖条目）。
pub fn gallery_icons() -> IconRegistry {
    IconRegistry::new().with(CUSTOM_MARK_ICON, CUSTOM_MARK_GLYPH)
}

/// 生成一张无外部文件依赖的程序化线性渐变图像资产，供 `AvatarImage` / `AspectRatio` / `ItemMedia` 演示。
fn gradient_image(width: u32, height: u32, start: [u8; 3], end: [u8; 3]) -> ImageAsset {
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    let w_denom = width.saturating_sub(1).max(1) as f32;
    let h_denom = height.saturating_sub(1).max(1) as f32;
    for y in 0..height {
        let ty = y as f32 / h_denom;
        for x in 0..width {
            let tx = x as f32 / w_denom;
            let t = (tx * 0.65 + ty * 0.35).clamp(0.0, 1.0);
            let lerp =
                |a: u8, b: u8| -> u8 { (a as f32 + (b as f32 - a as f32) * t).round() as u8 };
            pixels.push(lerp(start[0], end[0]));
            pixels.push(lerp(start[1], end[1]));
            pixels.push(lerp(start[2], end[2]));
            pixels.push(255);
        }
    }
    let info = ImageInfo::new(width, height)
        .expect("gallery procedural image dimensions must be valid")
        .with_alpha(ImageAlphaMode::Straight);
    ImageAsset::from_pixels(info, pixels).expect("gallery procedural image pixels must be valid")
}

/// 构造 gallery 演示页使用的 [`ImageRegistry`]（程序化头像与横幅样例）。
pub fn gallery_images() -> ImageRegistry {
    ImageRegistry::new()
        .with(
            "avatar-ada",
            gradient_image(64, 64, [79, 70, 229], [236, 72, 153]),
        )
        .with(
            "avatar-grace",
            gradient_image(64, 64, [14, 165, 233], [16, 185, 129]),
        )
        .with(
            "avatar-linus",
            gradient_image(64, 64, [245, 158, 11], [239, 68, 68]),
        )
        .with(
            "gallery-banner",
            gradient_image(160, 90, [30, 64, 175], [14, 165, 233]),
        )
}
