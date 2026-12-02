//! ZenUI 验证 gallery 与确定性离屏回归。
//!
//! `zenui-gallery` 不是公共 SDK crate：它把 intrinsic 控件、主题、方向、
//! 文本缩放与控件状态组合成可交互页面，并用同一棵界面生成离屏“绘制记录”
//! 黄金文件。离屏管线只读取公共 facade 与 `zenui-render` 的场景输出，
//! 不初始化 GPU、不读取系统字体、不访问网络，因此可以在没有显示适配器的
//! 机器上复现。
//!
//! 用法与策略见仓库的 gallery 与黄金回归页面；公开入口：
//!
//! - [`open_gallery_window`]：声明并显示可见 gallery 窗口（Windows 宿主）。
//! - [`golden`]：页面矩阵、canonical 投影、检查、更新与失败产物。
//! - [`Page`]：全部页面；离屏与可见 gallery 共用同一组组件。
//!
//! 黄金文件只比较已解析的绘制输入（几何、颜色、文本字形、图标与图像身份），
//! 不比较 GPU 光栅结果；抗锯齿、着色器与设备差异仍由 render 的 CPU 探针与
//! GPU smoke 覆盖。

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![allow(
    unused_braces,
    reason = "{} is the intentionally supported event-expression syntax"
)]

mod app;
mod assets;
pub mod golden;
mod pages;

pub use app::{GALLERY_WINDOW, GalleryApp, open_gallery_window};
pub use assets::{FONT_BYTES, FONT_FAMILY, HIGH_CONTRAST, gallery_images, text_assets};
pub use golden::{Cell, ThemeKind};
pub use pages::Page;
