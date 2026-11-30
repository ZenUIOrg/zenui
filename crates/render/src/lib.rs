//! 平台无关的呈现场景：把 presentation snapshot 布局成绝对逻辑几何、
//! 文本 run、命中测试和 caret/selection 几何。
//!
//! 输入是 [`zenui_presentation::PresentationSnapshot`]、[`Viewport`] 与宿主提供的 [`SceneEnv`]；
//! 输出是 [`Scene`]。每次构建都做一次完整 Taffy 重排，Node ID 原样保留。
//! 滚动偏移随 [`SceneEnv`] 进入，场景平移全部几何但不改变快照或 Node ID。
//! 重复构建可复用 [`SceneCache`] 的文本 layout；场景不持有闭包、平台句柄或
//! 第二棵保留树，也不读取运行时内部。
//!
//! 模块按职责拆分：`layout` 是 Taffy 布局与几何，`text` 是整形与测量，
//! `assets` 是应用文本资产，`scene` 是场景构建与交互环境，`paint` 是绘制
//! 入口与滚动条几何，`gpu` 是 wgpu/vello 设备与渲染器。公共类型只在根导出。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod assets;
pub mod gpu;
mod layout;
mod paint;
mod scene;
mod text;

pub use assets::{FontAsset, TextAssetError, TextAssets};
pub use gpu::{
    GpuContext, GpuRenderer, HighContrastColors, RenderError, RenderPalette, RenderTargetConfig,
};
pub use layout::geometry::{Point, Rect, Viewport};
pub use paint::Scrollbar;
pub use parley::FontData;
pub use scene::{
    Decoration, DecorationKind, InteractionPaths, PositionedGlyph, PresentationApply,
    PresentationView, ResolvedStyle, Scene, SceneCache, SceneElement, SceneEnv, SceneError,
    SceneKey, SceneRowBand, TextRun, Visual,
};
pub use wgpu;
