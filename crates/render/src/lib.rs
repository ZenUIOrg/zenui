//! 平台无关的呈现场景（Tier 2）：把 presentation snapshot 布局成绝对逻辑
//! 几何、文本 run、命中测试和 caret/selection 几何。
//!
//! 输入是 [`zenui_presentation::PresentationSnapshot`]、[`Viewport`] 与宿主提供的 [`SceneEnv`]；
//! 输出是 [`Scene`]。Node ID 原样保留。`Scene::build` 与 `Scene::build_with`
//! 每次做完整 Taffy 重排；[`SceneCache`] 为每个窗口树保留 Taffy 树与
//! `PresentationKey` 映射，`Scene::build_cached_with_delta` 按
//! `PresentationDelta` 只重排实际改变布局输入的脏子树，无法证明对应时回退
//! 全量重建（ADR-0042）。滚动偏移随 [`SceneEnv`] 进入，场景平移全部几何但
//! 不改变快照或 Node ID。重复构建复用 [`SceneCache`] 的文本 layout 与保留
//! 布局；场景不持有闭包、平台句柄或第二棵可修改界面树，也不读取运行时内部。
//!
//! 本 crate 依赖 `zenui-presentation` 与 `zenui-style`；启用默认开启的 `gpu` feature 后
//! 接入 `zenui-gpu`（Windows 经 `cfg(windows)` 条件接入原生 `zenui-dx12`，非 Windows 过渡期经
//! `cfg(not(windows))` 使用 `wgpu`），关闭 `gpu` 后可零 GPU 依赖编译纯 CPU 场景、布局与
//! 命中测试（供 `zenui-test` 等无头测试宿主复用）；Taffy、Parley、skrifa、可选 `zune-png`
//! 与 `vello_common` 只在这里接入。它不依赖 runtime、host、windows 或 facade；`scene`、
//! `PaintSink` 与 `zenui-gpu` 共同构成替换渲染后端的 seam。
//!
//! 模块按职责拆分：`layout` 是 Taffy 布局与几何，`text` 是整形、测量与彩色
//! 字形格式识别，`assets` 是应用文本资产，`scene` 是场景构建、层叠顺序、
//! overlay 放置与交互环境，`paint` 是面向后端无关 `PaintSink` 的绘制入口与滚动条几何，
//! `gpu` 是基于 `zenui-gpu` 的原生渲染器（Tier-0 解析 SDF、Tier-1 内联 `SparseStrips`、
//! 嵌套 `R8Unorm` 裁剪图集、隔离混合层与单提交 Render-Graph v3）。公共类型在
//! crate 根 re-export；`accessibility` 与 `gpu` 是公开子模块。
//!
//! 场景元素按绘制顺序排列：同级按 `z-index` 排序，页面内容层之后是窗口
//! overlay 层；命中反向扫描同一顺序。辅助功能树仍按快照逻辑顺序发布。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod accessibility;
mod assets;
#[cfg(feature = "gpu")]
pub mod gpu;
mod icon;
mod image;
mod layout;
mod paint;
mod palette;
mod scene;
mod sort_util;
mod text;

/// 当前构建是否编入了 Parley 内置复杂脚本与 CJK 词典分词数据（`complex-scripts` feature）。
#[must_use]
pub const fn has_compiled_complex_scripts() -> bool {
    cfg!(feature = "complex-scripts")
}

pub use accessibility::{
    AccessibilitySnapshot, AccessibleNode, ControlType, GridInfo, GridItemInfo, LiveRegion,
    RangeValue, ScrollGeometry, TableInfo, TableItemInfo, TextGeometry, role_control_type,
};
pub use assets::{FontAsset, TextAssetError, TextAssets};
#[cfg(all(feature = "gpu", feature = "infinite-canvas"))]
pub use gpu::infinite_canvas::{
    CanvasCpuOracleResult, CanvasGpuCullReadback, CanvasGpuRenderStats, GPU_CANVAS_NODE_STRIDE,
    InfiniteCanvasCamera, InfiniteCanvasGpuEngine, InfiniteCanvasNode, InfiniteCanvasScene,
    MAX_CANVAS_NODES, SpatialChunkGrid,
};
#[cfg(feature = "gpu")]
pub use gpu::{
    EarlyZPolicy, EarlyZStats, ExternalSurfaceDraw, GpuContext, GpuRenderer, MAX_EARLY_Z_OCCLUDERS,
    OutputPassParams, PersistentTarget, RenderError, RenderTargetConfig, early_z_depth_for_rank,
};
#[cfg(all(feature = "gpu", feature = "optical-material"))]
pub use gpu::{
    KawaseLevelPlan, MAX_KAWASE_LEVELS, OpticalMaterialSpec, PhaseLockedLevel,
    build_phase_locked_pyramid, kawase_level_plan, optical_safe_gutter_px,
};
pub use icon::{
    ICON_DESIGN_SIZE, IconBytecodeError, IconCap, IconCommand, IconElement, IconFlags, IconGlyph,
    IconGlyphData, IconJoin, IconLayerPaint, IconPath, IconPoint, IconRegistry, IconShape,
    OwnedIconGlyph, ResolvedIconGlyph, SvgPathError, rasterize_compositor_icon_bgra,
};
pub use image::{
    ImageAlphaMode, ImageAsset, ImageColorSpace, ImageElement, ImageError, ImageFormat,
    ImageHandle, ImageHandleFlags, ImageInfo, ImageRegistry, MAX_IMAGE_DIMENSION,
};
pub use layout::geometry::{Point, Rect, Viewport};
#[cfg(feature = "gpu")]
pub use paint::planned_encode_ops_for_target;
pub use paint::{PaintCache, PaintStats, Scrollbar, planned_encode_ops};
pub use palette::RenderPalette;
pub use parley::FontData;
pub use scene::{
    AnchorAlign, AnchorSide, AnchorVisibility, CaretMotion, CompositorAnimation,
    CompositorAnimationId, CompositorClip, CompositorMotionPlan, CompositorOffloadLayer,
    CompositorSpriteSpec, DEFAULT_SCROLL_TILE_RING_MAX_BYTES, DEFAULT_SCROLL_TILE_SIZE_PX, Damage,
    Decoration, DecorationKind, HdrOverlayCandidate, HdrOverlayDecision, HdrOverlayRejection,
    HitChain, HitChainLevel, HoverConvergence, HoverConvergenceKey, HoverConvergenceOutcome,
    HoverOscillationDiagnostic, InteractionPaths, LayoutStats, MAX_COMPOSITOR_LAYERS,
    MAX_COMPOSITOR_SPRITE_DIM, MOTION_FRAME_INTERVAL, MotionCheckpoint, NativeVisualClockEpoch,
    NativeVisualEntry, NativeVisualPlan, NativeVisualRole, PaintTransition, PhysicalAlign,
    PhysicalSide, PlacementArrow, PositionedGlyph, PresentationApply, PresentationView,
    PseudoSceneElement, PseudoSlot, RasterizedCompositorSprite, RectU32, ResolvedPlacement,
    ResolvedStyle, Scene, SceneCache, SceneElement, SceneEnv, SceneError, SceneKey, SceneLayer,
    SceneRowBand, ScrollAxis, ScrollBlitOp, ScrollContainer, ScrollDecoupleRejection, ScrollOffset,
    ScrollSnapTarget, ScrollTileCoord, ScrollTileRing, ScrollTileRingStats, Shadow,
    SmoothScrollTracker, SnapScrollKind, TextRun, Ticker, TintBackdrop, Visual, VisualSlice,
    VisualSlicePlan, VisualTransform2d, evaluate_spin_angle_at_clock,
};
pub use text::{
    ColorGlyphFormat, HyphenationProvider, SystemFontFamilyFiles, SystemFontFileRef,
    SystemFontProvider, SystemGenericFamily,
};
#[cfg(all(feature = "gpu", not(windows)))]
#[deprecated(
    note = "use `zenui_gpu` instead; `wgpu` has been removed on Windows and will be removed on all platforms in Stage 5"
)]
pub use wgpu;
pub use zenui_asset::{IconBitmap, TrayIconAsset, WindowIcon};
#[cfg(feature = "gpu")]
pub use zenui_gpu;
pub use zenui_style::cascade::{
    OverscrollVal, PointerEventsVal, ScrollBehaviorVal, ScrollSnapAlignAxis, ScrollSnapAlignVal,
    ScrollSnapAxis, ScrollSnapStopVal, ScrollSnapStrictness, ScrollSnapTypeVal, ScrollbarGutterVal,
    UserSelectVal,
};
pub use zenui_style::theme::{HighContrastColors, Theme};
pub use zenui_style::{Cursor, Direction};
