//! ZenUI 可见交互 gallery。
//!
//! `zenui-gallery` 不是公共 SDK crate：它以文档站式侧栏与全局外观开关承载
//! 真实可渲染、可点击验证的组件与基础能力页面，随后续组件交付逐页扩展。
//! 当前覆盖内建 Lucide 图标集合与自定义 SVG 图标注册。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

mod app;
mod pages;

use zenui_render::{IconRegistry, IconShape};

pub use app::{GALLERY_WINDOW, GalleryApp, open_gallery_window};
pub use pages::Page;

/// Gallery 自定义图标注册名；在图标页展示应用侧 `IconShape::from_svg_paths` 注册路径。
pub const CUSTOM_MARK_ICON: &str = "app-mark";

/// Gallery 自定义图标（`app-mark`）的 SVG 2 路径定义，作为注册表与检查器的单一事实源。
pub const CUSTOM_MARK_PATHS: [&str; 3] = ["M12 2L22 20H2Z", "M12 9v5", "M12 17h.01"];

/// 构造 gallery 使用的自定义 [`IconRegistry`]（所有内建 Lucide 字形同时保持可解析）。
pub fn gallery_icons() -> IconRegistry {
    let mark = IconShape::from_svg_paths(CUSTOM_MARK_PATHS)
        .expect("gallery custom SVG mark must be valid");
    IconRegistry::new().with(CUSTOM_MARK_ICON, mark)
}
