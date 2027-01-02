//! 从 presentation snapshot 构建平台无关的场景。
//!
//! 子模块按职责拆分：`build` 构建 Taffy 树与样式输入，`caret` 把多行输入的
//! 视觉行导航映射到 caret stops，`layout` 完成重排并发射元素几何，`style`
//! 解析 intrinsic 与声明，`conditions` 测量声明容器并完成 container 尺寸条件的
//! 第二次布局，`motion` 持有确定性时钟、paint 过渡与 overlay 进出场，
//! `overlay` 测量并放置 `overlay` intrinsic，`scroll` 推导每容器滚动范围与
//! 覆盖层，`stacking` 决定同级 z 顺序与 overlay 层的提升，`interaction` 携带
//! 宿主交互环境，`view` 跟踪每个树的呈现视图。
//!
//! 场景元素按绘制顺序排列：页面内容层在前，由 z-index 排序的子树在后；
//! 窗口 overlay 层最后发射，因此绘制覆盖页面内容、反向命中先于页面内容。
//! 辅助功能树仍按快照的逻辑顺序发布，两者共享同一份几何。

mod build;
#[cfg(test)]
mod builtin_css_sources;
mod caret;
mod cascade_bands;
mod cascade_bridge;
mod cascade_bridge_conv;
mod cascade_invalidation;
mod cascade_tree;
mod clip_path;
mod compositor;
#[cfg(test)]
mod compositor_tests;
mod conditions;
mod damage;
mod defaults;
mod element;
mod error;
mod hover_stability;
mod incremental;
mod incremental_eq;
mod interaction;
mod layout;
mod layout_overlay;
mod motion;
#[cfg(feature = "motion")]
mod motion_engine;
#[cfg(feature = "motion")]
mod motion_pass;
#[cfg(feature = "motion")]
mod motion_presence;
#[cfg(not(feature = "motion"))]
mod motion_stub;
#[cfg(not(feature = "motion"))]
use motion_stub as motion_engine;
#[cfg(not(feature = "motion"))]
use motion_stub as motion_pass;
#[cfg(not(feature = "motion"))]
use motion_stub as motion_presence;
mod motion_transform;
mod native_visual_plan;
mod overlay;
mod paint_record;
mod paint_visuals;
mod placement;
mod property_tree;
mod pseudo;
mod retained;
mod retained_diff;
mod scroll;
mod scroll_decouple;
mod scroll_snap;
mod spatial_grid;
mod stacking;
mod style;
mod style_interp;
mod text_decoration;
mod view;
mod visual_slices;

pub use caret::CaretMotion;
pub use compositor::{
    CompositorAnimation, CompositorAnimationId, CompositorClip, CompositorMotionPlan,
    CompositorOffloadLayer, CompositorSpriteSpec, MAX_COMPOSITOR_LAYERS, MAX_COMPOSITOR_SPRITE_DIM,
    RasterizedCompositorSprite, TintBackdrop,
};
pub use damage::Damage;
use element::{CaretStop, CharSpan};
pub use element::{HitChain, HitChainLevel, SceneElement, SceneKey};
pub use error::SceneError;
pub use hover_stability::{
    HoverConvergence, HoverConvergenceKey, HoverConvergenceOutcome, HoverOscillationDiagnostic,
};
pub(crate) use incremental::{ScenePatchManifest, effective_paint_bounds};
pub use interaction::{InteractionPaths, SceneEnv};
pub use motion::{MOTION_FRAME_INTERVAL, MotionCheckpoint, Ticker};
pub use native_visual_plan::{
    NativeVisualClockEpoch, NativeVisualEntry, NativeVisualPlan, NativeVisualRole,
    VisualTransform2d, evaluate_spin_angle_at_clock,
};
pub use overlay::{AnchorVisibility, PlacementArrow, ResolvedPlacement};
#[cfg(feature = "gpu")]
pub(crate) use paint_record::SelectionPaintMode;
pub use paint_record::{Decoration, DecorationKind, PositionedGlyph, TextRun, Visual};
pub(crate) use paint_record::{
    DisplayItem, DisplayItemKey, DisplayList, DisplayPayload, EffectSpan, ElementPart, PagedItems,
    PaintChunk, PaintElement, empty_text_runs_arc,
};
#[cfg(feature = "gpu")]
pub(crate) use paint_visuals::DynamicColorOverride;
pub(crate) use paint_visuals::{IconPaint, PaintVisuals};
pub use placement::{AnchorAlign, AnchorSide, PhysicalAlign, PhysicalSide};
#[cfg(all(feature = "effects", feature = "gpu"))]
pub(crate) use property_tree::MaskEffectData;
pub(crate) use property_tree::{ClipId, ClipShape, EffectId, PropertyTrees, TransformId};
#[cfg(feature = "gpu")]
pub(crate) use property_tree::{ClipTree, EffectGroupKey, TransformTree};
pub(crate) use pseudo::PaintKey;
#[cfg(feature = "gpu")]
pub(crate) use pseudo::{PlaceholderVisual, SelectionVisual};
pub use pseudo::{PseudoSceneElement, PseudoSlot};
pub use scroll::{ScrollAxis, ScrollContainer, ScrollOffset};
pub(crate) use scroll_decouple::plan_tier1s_scroll_decouple;
pub use scroll_decouple::{
    DEFAULT_SCROLL_TILE_RING_MAX_BYTES, DEFAULT_SCROLL_TILE_SIZE_PX, RectU32, ScrollBlitOp,
    ScrollDecoupleRejection, ScrollTileCoord, ScrollTileRing, ScrollTileRingStats,
};
#[cfg(feature = "gpu")]
pub(crate) use scroll_snap::scrollbar_gutter_insets;
pub use scroll_snap::{ScrollSnapTarget, SmoothScrollTracker, SnapScrollKind};
pub use stacking::SceneLayer;
pub use style::{PaintTransition, ResolvedStyle, Shadow};
#[cfg(feature = "gpu")]
pub(crate) use style_interp::{
    VisualLineIndex, effective_decoration_flags, resolve_decoration_thickness,
};
#[cfg(feature = "gpu")]
pub(crate) use text_decoration::{
    SelectionDecorationPlan, decoration_kind_flag, decoration_paint_margins,
    double_decoration_metrics, estimate_decoration_baseline, propagated_decoration_flags,
    resolve_restyled_propagated_line, resolve_selection_decoration_plan,
    resolve_selection_line_metrics, resolve_underline_offset_px, wavy_decoration_metrics,
};
pub use view::{PresentationApply, PresentationView};
pub use visual_slices::{
    HdrOverlayCandidate, HdrOverlayDecision, HdrOverlayRejection, VisualSlice, VisualSlicePlan,
};

pub(crate) use motion::PaintMatrix;

// `LayoutStats` 在场景模块内定义，与其他场景类型一起从 crate 根导出。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use zenui_presentation::{NodeId, PresentationDelta, PresentationSnapshot, SnapshotElement};
use zenui_style::cascade::PointerEventsVal;
use zenui_style::{Cursor, Direction};

use crate::assets::{TextAssetError, TextAssets};
use crate::layout::geometry::{Point, Rect, Viewport};
use crate::paint::Scrollbar;
use crate::palette::RenderPalette;
use crate::text::{CharRange, TextShaper};

use self::motion::Motion;
use self::overlay::anchor_visible as compute_anchor_visible;

/// 一次场景构建的布局计数（ADR-0042）。
///
/// 计数是确定性的整数：`nodes_recomputed` 是本次构建失效缓存或新建的保留
/// 布局节点数（元素与文本 leaf；合成根不计入）。全量重建至少等于快照节点数；
/// container 尺寸条件会让受影响的节点在第二次布局中再计数一次，因此可以
/// 超过节点总数。`full_rebuilds` 是丢弃保留布局的次数，0 或 1。测试与性能
/// 门禁经 [`Scene::layout_stats`] 读取。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutStats {
    nodes_recomputed: u64,
    styles_resolved: u64,
    nodes_emitted: u64,
    full_rebuilds: u32,
}

impl LayoutStats {
    pub(super) const fn incremental(nodes_recomputed: u64, styles_resolved: u64) -> Self {
        Self {
            nodes_recomputed,
            styles_resolved,
            nodes_emitted: 0,
            full_rebuilds: 0,
        }
    }

    pub(super) const fn full(nodes_recomputed: u64, styles_resolved: u64) -> Self {
        Self {
            nodes_recomputed,
            styles_resolved,
            nodes_emitted: 0,
            full_rebuilds: 1,
        }
    }

    /// 本次构建失效或新建的保留布局节点数。
    pub const fn nodes_recomputed(self) -> u64 {
        self.nodes_recomputed
    }

    /// 本次构建期间调用样式解析的元素次数。
    pub const fn styles_resolved(self) -> u64 {
        self.styles_resolved
    }

    /// 本次构建实际发射或增量重建的元素节点数（增量悬停时仅计脏节点数）。
    pub const fn nodes_emitted(self) -> u64 {
        self.nodes_emitted
    }

    /// 本次构建是否丢弃保留布局并全量重建；0 或 1。
    pub const fn full_rebuilds(self) -> u32 {
        self.full_rebuilds
    }

    /// 写入本次构建实际发射的节点数。
    pub(super) const fn with_nodes_emitted(mut self, nodes_emitted: u64) -> Self {
        self.nodes_emitted = nodes_emitted;
        self
    }

    /// 把每次构建都会重新测量的 overlay 节点并入重算数。
    pub(super) const fn with_overlay_nodes(mut self, nodes: u64) -> Self {
        self.nodes_recomputed += nodes;
        self
    }

    /// 把尺寸条件第二次布局失效的节点与重解析次数并入统计。
    pub(super) const fn plus_nodes(mut self, nodes: u64, styles_resolved: u64) -> Self {
        self.nodes_recomputed += nodes;
        self.styles_resolved += styles_resolved;
        self
    }
}

/// 一棵树的文本整形与保留布局缓存。
///
/// 宿主为每个窗口树持有一份并随窗口树释放。缓存按文本、字号、字重与断行
/// 宽度存储 Parley layout，并保留 Taffy 树、`PresentationKey` 映射与上次
/// 布局；快照或指针瞬态变化时只重新整形真正变化的文本，只重排被 delta
/// 标脏的子树。一个缓存只保留一棵树：把不同树交替交给同一实例会因根 key
/// 不匹配而全量重建。
///
/// 字体资产代际由构造固定：更换资产即构造新缓存，其首次构建是全量重建。
pub struct SceneCache {
    shaper: TextShaper,
    /// 最近一次构建的保留布局；`None` 时下一次构建是全量首帧。
    layout: Option<retained::RetainedLayout>,
    /// 确定性动画时钟与每棵树的过渡/进出场状态。
    motion: Motion,
    /// 最近一次发射的场景基线，供 Tier 1A/1B 增量发射 O(K) 复用。
    emit_baseline: Option<incremental::RetainedEmitBaseline>,
    /// 单调递增的无障碍投影代际；仅当快照语义、可见性、边界、焦点、滚动或编辑几何变化时递增。
    a11y_generation: u64,
}

impl SceneCache {
    /// 创建一个空的文本布局缓存。
    #[must_use]
    pub fn new() -> Self {
        Self {
            shaper: TextShaper::new(),
            layout: None,
            motion: Motion::new(),
            emit_baseline: None,
            a11y_generation: 0,
        }
    }

    /// 使用宿主经 Windows 注册表核实未安装的字体家族白名单创建文本布局缓存，
    /// 使 Tailwind `font-mono` 在未安装 macOS 前缀字体时无需触发全量 DirectWrite 扫描。
    #[cfg(windows)]
    #[must_use]
    pub fn with_verified_absent_fonts(verified_absent_families: Arc<[String]>) -> Self {
        Self {
            shaper: TextShaper::new_windows(verified_absent_families, None),
            layout: None,
            motion: Motion::new(),
            emit_baseline: None,
            a11y_generation: 0,
        }
    }

    /// 使用宿主核实缺席字体白名单与动态按需系统字体提供器创建 Windows 文本布局缓存，
    /// 遇非拉丁/非常规字重/特殊族时按需升级；配合关闭 `zenui-render/system-fonts` feature
    ///（如 `zenui-windows` 的配置）即可彻底消除 PE 导入表中的静态 `dwrite.dll` 依赖。
    #[cfg(windows)]
    #[must_use]
    pub fn with_windows_font_support(
        verified_absent_families: Arc<[String]>,
        system_font_provider: Arc<dyn crate::text::SystemFontProvider>,
    ) -> Self {
        Self {
            shaper: TextShaper::new_windows(verified_absent_families, Some(system_font_provider)),
            layout: None,
            motion: Motion::new(),
            emit_baseline: None,
            a11y_generation: 0,
        }
    }

    /// 使用延迟缺席字体探测回调与动态按需系统字体提供器创建 Windows 文本布局缓存：
    /// 默认仅加载 `Segoe UI` 启动子集且零注册表/字体目录扫描，直到首次整形非内置命名族
    /// （如 `font-mono` 栈中的 `SFMono-Regular`/`Menlo`/`Monaco`）时才按需执行 `absent_probe`。
    #[cfg(windows)]
    #[must_use]
    pub fn with_windows_font_support_lazy_absent(
        absent_probe: fn() -> Arc<[String]>,
        system_font_provider: Arc<dyn crate::text::SystemFontProvider>,
    ) -> Self {
        Self {
            shaper: TextShaper::new_windows_lazy_absent(absent_probe, Some(system_font_provider)),
            layout: None,
            motion: Motion::new(),
            emit_baseline: None,
            a11y_generation: 0,
        }
    }

    /// 用应用提供的字体与分词语料创建文本布局缓存。
    ///
    /// 字体在构造期注册并校验；空字节、非字体容器、没有可用家族、未注册的主家族
    /// 或回退家族都返回 typed error，不会推迟到绘制。默认不启用系统回退：已配置
    /// 字体覆盖的文本不会改用系统字体。
    ///
    /// # Errors
    ///
    /// 资产不满足 [`TextAssets`] 的约定时返回 [`TextAssetError`]。
    pub fn with_text_assets(assets: TextAssets) -> Result<Self, TextAssetError> {
        Ok(Self {
            shaper: TextShaper::with_assets(assets)?,
            layout: None,
            motion: Motion::new(),
            emit_baseline: None,
            a11y_generation: 0,
        })
    }

    /// 用应用字体资产与宿主动态系统字体提供器创建文本布局缓存。
    ///
    /// # Errors
    ///
    /// 资产不满足 [`TextAssets`] 的约定时返回 [`TextAssetError`]。
    pub fn with_text_assets_and_provider(
        assets: TextAssets,
        system_font_provider: Arc<dyn crate::text::SystemFontProvider>,
    ) -> Result<Self, TextAssetError> {
        Ok(Self {
            shaper: TextShaper::with_assets_and_provider(assets, Some(system_font_provider))?,
            layout: None,
            motion: Motion::new(),
            emit_baseline: None,
            a11y_generation: 0,
        })
    }

    /// 本缓存的确定性动画时钟。
    pub const fn ticker(&self) -> Ticker {
        self.motion.ticker()
    }

    /// 推进动画时钟；宿主在两次场景构建之间调用。
    ///
    /// 时钟只驱动动画中间帧（布局几何保持稳定，命中/caret/UIA 随当前帧变换，焦点显露与
    /// 锚点放置读取目标帧变换）。空闲时调用不产生任何变化，下一次构建报告 [`Scene::is_animating`] 为假。
    pub fn advance(&mut self, delta: Duration) {
        self.motion.advance(delta);
    }

    /// 丢弃 overlay 进入/退出记录与保留帧。
    ///
    /// 宿主在窗口隐藏或最终关闭时调用：被生命周期关闭的 overlay 不再等待
    /// 动画帧，重新显示后的第一帧直接呈现最终状态，不画出旧退出记录或从
    /// 旧进入进度继续。布局缓存与文本整形缓存不受影响。
    pub fn clear_overlay_animations(&mut self) {
        self.motion.clear_overlay_lifecycle();
        self.emit_baseline = None;
    }
}

impl Default for SceneCache {
    fn default() -> Self {
        Self::new()
    }
}

/// 一个窗口化 `For` 的行带几何；宿主据此把所属容器的滚动偏移换算成挂载
/// 窗口（ADR-0011、ADR-0048）。
///
/// `top` 是行带内容顶端的未平移内容坐标，`container` 是场景在布局祖先链上
/// 解析出的视口：最近的、在垂直轴上裁剪的元素；窗口根为 `None`。行带总高度
/// 恒为 `total_rows × row_height`，与当前挂载了哪些行无关。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneRowBand {
    key: u64,
    container: Option<NodeId>,
    top: f32,
    /// 行带顶端相对所属容器视口顶端的内容高度；窗口公式的起点。
    local_top: f32,
    row_height: f32,
    first_row: usize,
    total_rows: usize,
    /// 所属容器视口的高度（padding box）；窗口根是视口高度。
    viewport_height: f32,
    /// 所属容器已应用的垂直偏移；窗口根是整页偏移。
    offset: i32,
}

impl SceneRowBand {
    /// 跨快照稳定的行带键；用于 [`crate::Scene::row_bands`] 与运行时窗口更新。
    pub const fn key(self) -> u64 {
        self.key
    }

    /// 行带所属的滚动容器元素；窗口根为 `None`。
    ///
    /// 这是场景解析后的视口：从顶端 spacer 的实际布局祖先链向上，第一个
    /// 在垂直轴上裁剪（`overflow` 非 `visible`）的元素。它可能不消费用户
    /// 滚动（`hidden`），此时偏移恒为零；场景仍按它的 padding box 报告窗口。
    pub const fn container(self) -> Option<NodeId> {
        self.container
    }

    /// 行带内容顶端的未平移内容坐标；不随任何滚动偏移改变。
    pub const fn top(self) -> f32 {
        self.top
    }

    /// 已解析的统一行槽高度（逻辑点）。
    pub const fn row_height(self) -> f32 {
        self.row_height
    }

    /// 当前已挂载的起始行。
    pub const fn first_row(self) -> usize {
        self.first_row
    }

    /// 完整行数。
    pub const fn total_rows(self) -> usize {
        self.total_rows
    }

    /// 所属容器视口的高度（padding box）；窗口根是视口高度。
    pub const fn viewport_height(self) -> f32 {
        self.viewport_height
    }

    /// 所属容器已应用的垂直偏移；窗口根是整页偏移。
    pub const fn offset(self) -> i32 {
        self.offset
    }
}

/// 一次完整重排的结果；几何都是逻辑像素与绝对坐标。
#[derive(Clone, Debug)]
pub struct Scene {
    /// 本次构建的过程内身份；绘制记录缓存据此判断准备结果是否仍对应同一份场景。
    ///
    /// 只用于同一进程内的对象同一性，不进入任何持久契约；确定性计数不读取它。
    id: u64,
    /// 构建这份场景的缓存键；快照 revision、环境代际与交互路径代际。
    key: SceneKey,
    /// `SceneEnv` 的 [`zenui_style::theme::Theme`] 解析出的绘制调色板；
    /// 后端从场景取色，不再接受第二份调色板输入。
    palette: RenderPalette,
    viewport: Viewport,
    direction: Direction,
    content_extent: Rect,
    scroll_offset: i32,
    max_scroll_offset: i32,
    /// 滚动容器（窗口根在前），按发射顺序。
    scroll_containers: Arc<Vec<ScrollContainer>>,
    /// `NodeId -> scroll_containers` 下标 O(1) 索引（窗口根 `None` 固定位于下标 0）。
    scroll_container_index: Arc<HashMap<NodeId, u32>>,
    /// 各启用 `scroll-snap-type` 滚动容器收集的吸附目标集合。
    snap_targets: Arc<HashMap<Option<NodeId>, Vec<ScrollSnapTarget>>>,
    /// 覆盖式滚动条（根在前），按发射顺序；命中反向读取。
    scrollbars: Arc<Vec<Scrollbar>>,
    elements: Arc<Vec<SceneElement>>,
    /// `NodeId -> elements` 下标的 O(1) 哈希索引（纯绘制帧零拷贝共享，消除无障碍与命中 O(N) 扫描）。
    node_index: Arc<HashMap<NodeId, u32>>,
    /// 仅参与布局与绘制的合成伪元素盒（`::before` / `::after`），不进入 `elements`、命中或 UIA。
    pseudo_elements: Arc<Vec<PseudoSceneElement>>,
    /// 与视口相交且未被裁剪为空的元素在 `elements` 中的下标，按 CSS 2.2 Appendix E 绘制顺序。
    ///
    /// 命中与可见枚举只遍历这份索引；`elements` 仍保留全部已提交元素，供
    /// Node 查询与辅助功能树使用。
    visible: Arc<Vec<u32>>,
    /// 本帧场景的三棵正交属性树（变换、裁剪、效果组）。
    property_trees: Arc<PropertyTrees>,
    /// 按最终 CSS 2.2 Appendix E 绘制顺序排列的分块展示列表（含元素、合成伪元素、
    /// 拆分前景、内联滚动条与末尾嫁接的退出 overlay 绘制条目）。
    display_list: DisplayList,
    /// `display_list.items` 中活跃场景条目数量；该下标之后的退出 overlay 保留条目绝不参与命中或滚动条查询。
    live_display_item_count: usize,
    /// 窗口化 `For` 的行带几何，保持挂载顺序。
    row_bands: Arc<Vec<SceneRowBand>>,
    decorations: Arc<Vec<Decoration>>,
    caret_visible: bool,
    /// 本次构建的布局计数；保留布局与全量重建共用同一份场景结构。
    layout_stats: LayoutStats,
    /// 无障碍投影代际；与上一帧相同时宿主跳过无障碍树重建与 UIA 发布。
    a11y_generation: u64,
    /// Tier 1A/1B 增量发射产出的精确变更项清单，供 `PaintCache::diff` 跳过 O(N) 全表扫描。
    patch_manifest: Option<Arc<ScenePatchManifest>>,
    /// 是否存在需要下一帧的动画（paint 过渡、overlay 进入或退出）。
    animating: bool,
    /// 有活动动画时的下一帧延迟；空闲时为 `None`。
    frame_delay: Option<Duration>,
    /// 本帧场景的平台无关硬件合成器离载计划（无限匀速旋转纯矢量图标等）。
    compositor_plan: CompositorMotionPlan,
    /// 正在退出、仍以绘制记录存在的 overlay 根；按退出开始顺序。
    exiting_overlay_roots: Vec<NodeId>,
    /// 本帧完成进入动画（或首次呈现时直接到达最终状态）的 overlay 根。
    entered_overlay_roots: Vec<NodeId>,
    /// 本帧完成退出动画的 overlay 根；每个根只出现一次。
    exited_overlay_roots: Vec<NodeId>,
    /// 位于关闭 `overlay` 子树中的元素身份。
    ///
    /// 这些元素仍在已提交快照中，但本帧没有布局、绘制或命中记录；锚点事实
    /// 用它把“存在但被关闭子树隐藏”与“身份不存在”区分开。
    hidden_overlay_nodes: Arc<HashSet<NodeId>>,
}

/// 进程内场景构建序号；只用于绘制记录缓存的准备结果匹配。
static NEXT_SCENE_ID: AtomicU64 = AtomicU64::new(1);

fn next_scene_id() -> u64 {
    NEXT_SCENE_ID.fetch_add(1, Ordering::Relaxed)
}

impl Scene {
    /// 用默认环境完整重排一次快照；没有指针瞬态与交互路径。
    pub fn build(snapshot: &PresentationSnapshot, viewport: Viewport) -> Result<Self, SceneError> {
        Self::build_with(
            snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
        )
    }

    /// 用宿主提供的呈现环境与交互路径完整重排一次快照。
    ///
    /// 每次调用都重新构建 Taffy 树，Node ID 原样保留；请求的偏移会夹到内容
    /// 范围，实际值见 [`Scene::scroll_offset`]。`env.hovered/pressed` 是内建
    /// 视觉的派生值；路径为空时按单个节点处理，非空时 `hover:`/`active:`
    /// 条件对路径内任意元素成立。
    pub fn build_with(
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) -> Result<Self, SceneError> {
        let mut cache = SceneCache::new();
        Self::build_cached(snapshot, viewport, env, paths, &mut cache)
    }

    /// 与 [`Scene::build_with`] 相同，但复用调用方持有的文本与保留布局缓存。
    ///
    /// 适合消息循环中的重复构建：未变化的文本不需要重新整形，快照未变时也
    /// 不需要重排。没有 delta 时，快照 revision 前进会全量重建；同一快照的
    /// 环境或交互路径变化只重解析受影响的样式。缓存只影响构建耗时，不改变
    /// 场景几何、字形或快照语义。
    pub fn build_cached(
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        cache: &mut SceneCache,
    ) -> Result<Self, SceneError> {
        Self::build_cached_with_delta(snapshot, None, viewport, env, paths, cache)
    }

    /// 用已发布的累计 delta 构建场景；这是宿主持久保留布局的入口。
    ///
    /// `delta` 必须相对缓存中已应用的 revision 累计（`from_revision` 相等、
    /// `to_revision` 等于快照 revision）。连续 delta 与 viewport/DPR 变化只
    /// 重排实际受影响的子树；缺失、断档、与保留树无法逐键对应、根 key 序列、
    /// direction 或文本缩放变化时丢弃保留布局全量重建。两种路径发射同一份
    /// 完整场景；计数见 [`Scene::layout_stats`]。
    pub fn build_cached_with_delta(
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        cache: &mut SceneCache,
    ) -> Result<Self, SceneError> {
        cache.build_scene(snapshot, delta, viewport, env, paths)
    }

    /// 构建这份场景的缓存键：快照 revision、环境代际与交互路径代际。
    pub const fn cache_key(&self) -> SceneKey {
        self.key
    }

    /// 本次构建从 `SceneEnv` 主题解析出的绘制调色板。
    ///
    /// 主题的颜色 token 在这里一次性映射成绘制颜色；GPU 编码、清屏色与
    /// 绘制记录缓存都读取这一份。主题缺少调色板需要的颜色 token 时场景
    /// 构建返回 [`SceneError::MissingThemeToken`]。
    pub const fn palette(&self) -> RenderPalette {
        self.palette
    }

    /// 本次构建的布局计数（ADR-0042）。
    ///
    /// `nodes_recomputed` 是失效缓存或新建的保留布局节点数；全量重建等于
    /// 快照节点数。`full_rebuilds` 是丢弃保留布局的次数，0 或 1。
    pub const fn layout_stats(&self) -> LayoutStats {
        self.layout_stats
    }

    /// 无障碍投影代际；与上一帧相同时表示无障碍树所需几何、可见性与语义均未变化，宿主可跳过重建与发布。
    pub const fn a11y_generation(&self) -> u64 {
        self.a11y_generation
    }

    /// 增量发射产出的精确脏项清单；全量发射帧为 `None`。
    pub(crate) fn patch_manifest(&self) -> Option<&ScenePatchManifest> {
        self.patch_manifest.as_deref()
    }

    /// 增量发射产出的精确脏项清单共享句柄；供 `PaintFrame` 与增量 SDF 规划器零拷贝持有。
    pub(crate) fn patch_manifest_arc(&self) -> Option<&Arc<ScenePatchManifest>> {
        self.patch_manifest.as_ref()
    }

    /// 构建该场景的 viewport；scale 未参与布局。
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// 是否存在需要后续帧的动画。
    ///
    /// 为真时宿主应推进 [`SceneCache::advance`] 并按 [`Scene::frame_delay`]
    /// 安排下一帧；动画完成或系统减少动态（`reduced_motion`）下为假，宿主可以停止调度（与高对比度正交）。
    pub const fn is_animating(&self) -> bool {
        self.animating
    }

    /// 下一帧的延迟；空闲时为 `None`。
    ///
    /// 有活动动画时是帧间隔与最近完成时刻的较小值。宿主用它调度，不需要
    /// 自行推导动画状态。
    pub const fn frame_delay(&self) -> Option<Duration> {
        self.frame_delay
    }

    /// 正在退出、仍以绘制记录存在的 overlay 根。
    ///
    /// 这些子树已经不在快照与元素列表中：不可命中，也不进入辅助功能树；
    /// 退出完成后两侧都为空。
    pub fn exiting_overlay_roots(&self) -> &[NodeId] {
        &self.exiting_overlay_roots
    }

    /// 本帧完成进入动画的 overlay 根。
    ///
    /// 没有过渡声明、时长为零或系统减少动态时，首次成功构建即报告完成；
    /// 每个根在它的进入阶段只出现一次。宿主把这些读数交给 runtime，后者
    /// 运行 `on:enterfinished` 槽。
    pub fn entered_overlay_roots(&self) -> &[NodeId] {
        &self.entered_overlay_roots
    }

    /// 本帧完成退出动画的 overlay 根。
    ///
    /// 根已经不在快照与元素列表中；报告只出现一次，之后退出记录被丢弃。
    pub fn exited_overlay_roots(&self) -> &[NodeId] {
        &self.exited_overlay_roots
    }

    /// 构建该场景的界面方向。
    ///
    /// 方向来自 [`SceneEnv`]，决定该场景的 flex 主轴、逻辑对齐、文本起始
    /// 对齐、滚动条侧与方向性图形镜像。
    pub const fn direction(&self) -> Direction {
        self.direction
    }

    /// 滚动前的内容范围：原点是 `(0, 0)`，宽度等于 viewport 宽度，高度是
    /// 合成根按像素对齐后的高度且不小于 viewport 高度。
    pub const fn content_extent(&self) -> Rect {
        self.content_extent
    }

    /// 场景实际采用的滚动偏移；请求值已夹到内容范围。
    pub const fn scroll_offset(&self) -> i32 {
        self.scroll_offset
    }

    /// 最大可用滚动偏移：内容高度减 viewport 高度，向下取整且不小于 0。
    pub const fn max_scroll_offset(&self) -> i32 {
        self.max_scroll_offset
    }

    /// 覆盖在视口行内末端边缘的滚动条几何；内容能够滚动且 thumb 短于轨道时才存在。
    ///
    /// 由 viewport、内容范围、已应用偏移、最大偏移与场景方向推导，不新增
    /// 元素或快照属性，也不改变布局与 Node ID。LTR 下轨道在右缘，RTL 下在
    /// 左缘；thumb 高度按 viewport/content 比例缩放且最小 24 逻辑像素；
    /// 轨道短于最小 thumb 或 thumb 会填满轨道的退化视口不绘制。GPU 绘制与
    /// 宿主命中测试使用同一份几何。
    pub fn scrollbar(&self) -> Option<Scrollbar> {
        Scrollbar::from_metrics(
            self.viewport,
            self.content_extent,
            self.scroll_offset,
            self.max_scroll_offset,
            self.direction,
        )
        .map(|bar| {
            bar.with_colors(
                self.scroll_container(None)
                    .and_then(|c| c.scrollbar_color()),
            )
        })
    }

    /// 本次场景的全部滚动容器，窗口根在前，其余按发射顺序。
    pub fn scroll_containers(&self) -> &[ScrollContainer] {
        &self.scroll_containers
    }

    /// 按容器元素身份查找滚动度量；`None` 表示窗口根。
    pub fn scroll_container(&self, node: Option<NodeId>) -> Option<&ScrollContainer> {
        match node {
            None => self
                .scroll_containers
                .first()
                .filter(|c| c.node().is_none()),
            Some(id) => {
                let &idx = self.scroll_container_index.get(&id)?;
                self.scroll_containers.get(idx as usize)
            }
        }
    }

    /// 返回指定滚动容器收集的全部吸附目标（未启用 `scroll-snap-type` 时为空切片）。
    pub fn scroll_snap_targets(&self, container: Option<NodeId>) -> &[ScrollSnapTarget] {
        self.snap_targets.get(&container).map_or(&[], Vec::as_slice)
    }

    /// 按 CSS Scroll Snap 1 求解容器从 `current` 滚向 `intended` 的最终吸附落点。
    pub fn snap_offset_for(
        &self,
        container: Option<NodeId>,
        current: ScrollOffset,
        intended: ScrollOffset,
        kind: SnapScrollKind,
    ) -> ScrollOffset {
        let Some(sc) = self.scroll_container(container) else {
            return intended;
        };
        let direction = container
            .and_then(|id| self.node(id))
            .map_or(self.direction, |el| el.resolved_style().direction());
        scroll_snap::solve_snap_offset(
            sc,
            self.scroll_snap_targets(container),
            direction,
            current,
            intended,
            kind,
        )
    }

    /// 沿指定滚动轴解析指针下的滚动链，严格遵守每容器的 `overscroll-behavior-{x,y}` 阻断边界。
    pub fn scroll_chain_at_axis(&self, point: Point, axis: ScrollAxis) -> Vec<Option<NodeId>> {
        scroll_snap::scroll_chain_at_axis(self, point, axis)
    }

    /// 本次场景是否由 Tier-1A/1B/1C 纯视觉/叶变换增量补丁产出（布局几何与滚动范围严格不变）。
    pub fn is_incremental_patch(&self) -> bool {
        self.patch_manifest.is_some()
    }

    /// 本帧场景的硬件合成器离载计划（宿主可据此把合格的无限匀速旋转图标交由原生合成器驱动）。
    pub fn compositor_plan(&self) -> &CompositorMotionPlan {
        &self.compositor_plan
    }

    /// 当宿主已实际兑现 `realized` 列表中的离载图层时，返回下一次仍须由 CPU 驱动的帧延迟；
    /// 若本帧全部活跃动画均由已兑现图层与离屏裁剪覆盖，返回 `None` 允许宿主停表休眠。
    pub fn cpu_frame_delay(&self, realized: &[CompositorAnimationId]) -> Option<Duration> {
        if !self.animating {
            return None;
        }
        if self.compositor_plan.covers_all_animations(realized) {
            return None;
        }
        self.frame_delay
    }

    /// 根据宿主实际兑现的离载图层集合，返回主交换链渲染时应省略的有序展示项下标列表。
    pub fn omitted_display_items(&self, realized: &[CompositorAnimationId]) -> Vec<u32> {
        if realized.is_empty() || self.compositor_plan.layers().is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(realized.len().min(self.compositor_plan.layers().len()));
        for layer in self.compositor_plan.layers() {
            if realized.contains(&layer.id) {
                out.push(layer.item_index);
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// 覆盖式滚动条列表（按发射顺序：窗口根在前，元素容器在后；实际绘制与遮挡顺序以
    /// `DisplayList` 与 [`Self::scrollbar_at`] 为准）。
    pub fn scrollbars(&self) -> &[Scrollbar] {
        &self.scrollbars
    }

    /// 仅包含本帧活跃场景条目的展示列表正序迭代器（排除末尾嫁接的退出 overlay 保留项）。
    fn live_display_items_iter(&self) -> impl Iterator<Item = &DisplayItem> {
        self.display_list
            .items
            .iter_prefix(self.live_display_item_count)
    }

    /// 按与绘制一致的 CSS 2.2 Appendix E 规则校验单条元素展示项是否在 `point` 命中。
    ///
    /// 伪元素与退出保留项的 `scene_element_idx` 恒为 `None`；拆分根的桶 4 [`ElementPart::ForegroundOnly`]
    /// 仅在自身前景内容盒（直接文本/输入/图标/图像）与内容区裁剪内命中，不遮挡下层负 `z-index` 子项。
    fn element_item_hits_point(
        &self,
        item: &DisplayItem,
        pe: &PaintElement,
        part: ElementPart,
        point: Point,
    ) -> Option<&SceneElement> {
        let idx = item.scene_element_idx? as usize;
        let element = self.elements.get(idx)?;
        if element.hit_transparent {
            return None;
        }
        let check_bounds = if part == ElementPart::ForegroundOnly {
            element.paint_bounds
        } else {
            element.visual_bounds
        };
        if point.x < check_bounds.x - 1e-3
            || point.x > check_bounds.right() + 1e-3
            || point.y < check_bounds.y - 1e-3
            || point.y > check_bounds.bottom() + 1e-3
        {
            return None;
        }
        let local_pt = element.scene_to_local(point)?;
        let (in_shape, clip_id) = match part {
            ElementPart::Full | ElementPart::BackdropOnly => {
                let local_box = Rect::new(0.0, 0.0, element.rect.width, element.rect.height);
                (
                    clip_path::border_box_hit_contains(
                        local_box,
                        pe.resolved,
                        pe.paint_visuals.as_deref(),
                        local_pt,
                    ),
                    element.clip_id,
                )
            }
            ElementPart::ForegroundOnly => (
                pe.foreground_hit_rects
                    .iter()
                    .any(|rect| rect.contains(local_pt)),
                element.content_clip_id,
            ),
        };
        if !in_shape {
            return None;
        }
        self.property_trees
            .clips
            .contains_point(&self.property_trees.transforms, clip_id, point)
            .then_some(element)
    }

    /// 指针下的滚动条；按活跃展示列表绘制顺序反向命中，支持容器变换、裁剪树与上层元素遮挡。
    ///
    /// 命中遵循 ADR-0077：`opacity: 0` 滚动条保持可命中，而 `visibility: hidden`、`pointer-events: none`、
    /// 空裁剪区与正在退出的 overlay 保留项均不可命中；伪元素绝不遮挡滚动条。返回对应容器的
    /// [`Scrollbar`] 记录（拖动时宿主经 [`Self::local_scrollbar`] 与 [`Self::scrollbar_local_point`]
    /// 在容器本地坐标系换算 thumb 位移）。
    pub fn scrollbar_at(&self, point: Point) -> Option<Scrollbar> {
        if self.scrollbars.is_empty() {
            return None;
        }
        let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        if !viewport.contains(point) {
            return None;
        }
        let pt = &self.property_trees;
        for idx in self
            .display_list
            .spatial_grid
            .query_point_rev(point, self.live_display_item_count)
        {
            let item = &self.display_list.items[idx as usize];
            match &item.payload {
                DisplayPayload::Scrollbar(local_bar) => {
                    let local_bar = **local_bar;
                    if let Some(owner) = local_bar.container() {
                        let Some(element) = self.node(owner) else {
                            continue;
                        };
                        if !element.resolved_style().is_css_visible()
                            || element.hit_transparent
                            || element.pointer_events() == PointerEventsVal::None
                        {
                            continue;
                        }
                    }
                    if !pt.clips.contains_point(&pt.transforms, item.clip_id, point) {
                        continue;
                    }
                    let Some(local_pt) =
                        pt.transforms
                            .scene_to_local(item.transform_id, item.local_offset, point)
                    else {
                        continue;
                    };
                    if local_bar.hit(local_pt) {
                        return self
                            .scrollbars
                            .iter()
                            .copied()
                            .find(|bar| {
                                bar.container() == local_bar.container()
                                    && bar.axis() == local_bar.axis()
                            })
                            .or(Some(local_bar));
                    }
                }
                DisplayPayload::Element { element: pe, part } => {
                    if self
                        .element_item_hits_point(item, pe, *part, point)
                        .is_some()
                    {
                        // 上层可命中元素（如模态背板、更高 z-index 兄弟或覆盖在滚动条之上的前景文本）遮挡下方滚动条。
                        return None;
                    }
                }
            }
        }
        None
    }

    /// 查找指定容器与轴向在元素本地边框盒坐标系下的活跃内联滚动条几何（窗口根位于视口坐标系）。
    ///
    /// 宿主滚动条拖动结合 [`Scene::scrollbar_local_point`] 使用，使旋转/缩放容器内的
    /// 滚动条 thumb 拖动与视觉位置保持几何一致；退出中的 overlay 保留项不会返回。
    pub fn local_scrollbar(
        &self,
        container: Option<NodeId>,
        axis: ScrollAxis,
    ) -> Option<Scrollbar> {
        self.live_display_items_iter()
            .find_map(|item| match &item.payload {
                DisplayPayload::Scrollbar(bar)
                    if bar.container() == container && bar.axis() == axis =>
                {
                    Some(**bar)
                }
                _ => None,
            })
    }

    /// 将场景坐标点换算到指定滚动容器的本地边框盒坐标系（窗口根返回原点自身）；奇异变换返回 `None`。
    pub fn scrollbar_local_point(&self, container: Option<NodeId>, point: Point) -> Option<Point> {
        match container {
            None => Some(point),
            Some(id) => self.node(id)?.scene_to_local(point),
        }
    }

    /// 指针下最深的可滚动容器到窗口根的候选链。
    ///
    /// 只包含该点实际命中的元素祖先中接受用户滚动的容器，按由内到外排列；
    /// 末项是窗口根（`None`）。指针落在 overlay 层且层内没有可滚动容器时
    /// 返回空链：overlay 内的滚轮默认不传给页面。命中点不在任何元素上
    /// （例如合成根间隙）或落在视口外时返回只含窗口根的链。
    pub fn scroll_chain_at(&self, point: Point) -> Vec<Option<NodeId>> {
        let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        if !viewport.contains(point) {
            // 视口外的滚轮（例如焦点路由把远处窗口的滚轮送进来）回落到
            // 窗口根；overlay 的 opt-out 只作用于真正落在层内的指针。
            return vec![None];
        }
        let Some(target) = self.hit_test(point) else {
            return vec![None];
        };
        self.scroll_chain_from(target)
    }

    /// 某个元素祖先链上的可滚动容器，由内到外；末项是窗口根。
    ///
    /// 键盘滚动以焦点元素的这条链为准。overlay 层内同样不越过层边界。
    pub fn scroll_chain_for_node(&self, node: NodeId) -> Vec<Option<NodeId>> {
        self.scroll_chain_from(node)
    }

    fn scroll_chain_from(&self, node: NodeId) -> Vec<Option<NodeId>> {
        let Some(target) = self.node(node) else {
            return Vec::new();
        };
        let overlay = target.layer() == SceneLayer::Overlay;
        let mut chain = Vec::new();
        let mut current = Some(node);
        while let Some(id) = current {
            let Some(element) = self.node(id) else {
                break;
            };
            if overlay && element.layer() != SceneLayer::Overlay {
                // 越过 overlay 根后不再向页面链传递。
                break;
            }
            if let Some(container) = self.scroll_container(Some(id))
                && (container.accepts_horizontal() || container.accepts_vertical())
            {
                chain.push(Some(id));
            }
            current = element.parent();
        }
        if !overlay {
            chain.push(None);
        }
        chain
    }

    /// 把 `node` 显露到视口内所需的目标矩形（ADR-0077 / ADR-0079）。
    ///
    /// caret 几何优先；没有 caret 时使用该节点非折叠 selection 装饰的并集；
    /// 两者都没有时使用元素目标帧经变换后的可视化边框盒（无动效时等同当前视觉边界）。
    pub fn reveal_rect_for(&self, node: NodeId) -> Option<Rect> {
        let element = self.node(node)?;
        if let Some(caret) = self.caret(node) {
            return Some(caret);
        }
        let mut selection: Option<Rect> = None;
        for decoration in self.decorations.iter().filter(|decoration| {
            decoration.node == node && decoration.kind == DecorationKind::Selection
        }) {
            selection =
                Some(selection.map_or(decoration.rect, |rect| union_rect(rect, decoration.rect)));
        }
        Some(selection.unwrap_or_else(|| element.target_visual_bounds()))
    }

    /// 把 `node` 逐层显露到最近的可滚动祖先所需的偏移变化，由内到外。
    ///
    /// 目标矩形由 [`Scene::reveal_rect_for`] 选择：caret 优先于 selection，
    /// selection 优先于元素边框盒。只返回实际改变偏移的项；窗口根只做垂直
    /// 显露。内层调整后的几何会继续影响外层判断，内容范围夹取后的残余位移
    /// 被接受（最多夹到端点）。
    pub fn scroll_offsets_to_reveal(&self, node: NodeId) -> Vec<(Option<NodeId>, ScrollOffset)> {
        self.scroll_offsets_to_reveal_within(node, None)
    }

    /// 提取显露目标的 `(本地矩形, 对应世界变换, 是否编辑位置)`，供逐层容器本地坐标系显露计算复用。
    pub(super) fn reveal_local_geometry(
        &self,
        node: NodeId,
        element: &SceneElement,
    ) -> (Rect, PaintMatrix, bool) {
        if let Some(world_caret) = self.caret(node) {
            return match element.inv_world_transform {
                Some(inv) => (inv.map_rect(world_caret), element.world_transform, true),
                None => (world_caret, PaintMatrix::IDENTITY, true),
            };
        }
        for item in self.live_display_items_iter() {
            if item.owner_id != Some(node) {
                continue;
            }
            if let DisplayPayload::Element { element: pe, part } = &item.payload
                && *part != ElementPart::BackdropOnly
            {
                if let Some(caret) = pe.caret {
                    return (caret, element.world_transform, true);
                }
                let mut sel: Option<Rect> = None;
                for &(kind, rect) in &pe.decorations {
                    if kind == DecorationKind::Selection {
                        sel = Some(sel.map_or(rect, |acc| union_rect(acc, rect)));
                    }
                }
                if let Some(sel_rect) = sel {
                    return (sel_rect, element.world_transform, true);
                }
                break;
            }
        }
        let mut world_sel: Option<Rect> = None;
        for decoration in self.decorations.iter().filter(|decoration| {
            decoration.node == node && decoration.kind == DecorationKind::Selection
        }) {
            world_sel =
                Some(world_sel.map_or(decoration.rect, |rect| union_rect(rect, decoration.rect)));
        }
        if let Some(sel_rect) = world_sel {
            return match element.inv_world_transform {
                Some(inv) => (inv.map_rect(sel_rect), element.world_transform, true),
                None => (sel_rect, PaintMatrix::IDENTITY, true),
            };
        }
        (
            element.target_local_rect(),
            element.target_world_transform,
            false,
        )
    }

    /// 与 [`Scene::scroll_offsets_to_reveal`] 相同，但容器链停在 `boundary`。
    ///
    /// 目标是 `boundary` 自身或其后代时，显露只滚动它内部的可滚动容器，
    /// 不触碰它的祖先与窗口根；目标不在 `boundary` 子树内时返回空，与背景
    /// inert 的显式滚动请求一致。`None` 保持 overlay 层边界：层内元素不
    /// 显露到页面容器。
    pub fn scroll_offsets_to_reveal_within(
        &self,
        node: NodeId,
        boundary: Option<NodeId>,
    ) -> Vec<(Option<NodeId>, ScrollOffset)> {
        scroll_snap::scroll_offsets_to_reveal_within(self, node, boundary)
    }

    /// 是否绘制 caret；几何在 `decorations` 中保留，供 IME 定位使用。
    pub const fn caret_visible(&self) -> bool {
        self.caret_visible
    }

    /// caret 闪烁或组合期间隐藏绘制，但不影响 caret 几何查询。
    pub const fn set_caret_visible(&mut self, visible: bool) {
        self.caret_visible = visible;
    }

    /// 已提交元素，按最终绘制顺序，几何已按滚动偏移平移。
    ///
    /// 同级按 `z-index` 升序、同值按声明顺序；在所属层内每个元素的子树
    /// 保持连续（被提升到 overlay 层的根及其子树整体推迟到层末）。页面
    /// 内容层在前，窗口 overlay 层在后，层边界不参与 z 值比较。没有
    /// z-index 与 overlay 提升时，顺序与快照先序一致。辅助功能树不读取
    /// 本顺序。
    ///
    /// viewport 外的元素仍在列表中并保留几何，但不生成 glyph run 与 caret
    /// stops；窗口变大、滚动或内容移动后按新 viewport 重新生成。
    pub fn elements(&self) -> &[SceneElement] {
        &self.elements
    }

    /// 场景中已生成的 `::before` 与 `::after` 伪元素盒（按发射遍历顺序，保留布局空间诊断几何）。
    ///
    /// 伪元素盒参与布局、按 CSS 2.2 Appendix E 顺序进入 `DisplayList` 绘制与增量 damage，
    /// 但绝不进入 [`Scene::elements`]、[`Scene::hit_test`] 或 UIA 辅助功能树。
    pub fn pseudo_elements(&self) -> &[PseudoSceneElement] {
        &self.pseudo_elements
    }

    /// 按源元素与伪元素槽位查找对应的只读伪元素盒；未生成时返回 `None`。
    pub fn pseudo_element(&self, owner: NodeId, slot: PseudoSlot) -> Option<&PseudoSceneElement> {
        self.pseudo_elements
            .iter()
            .find(|pseudo| pseudo.owner() == owner && pseudo.slot() == slot)
    }

    /// 按 Node ID O(1) 查找场景元素；离屏元素同样可查询。
    pub fn node(&self, id: NodeId) -> Option<&SceneElement> {
        let &idx = self.node_index.get(&id)?;
        self.elements.get(idx as usize)
    }

    /// 本次场景发布的进程内序号；同一棵树的后续成功构建严格更大。
    ///
    /// 宿主把它随锚点事实一起提交；runtime 据此拒绝旧场景的迟到读数，
    /// 不把上一帧的可见性应用给新的关系或内容。
    pub const fn sequence(&self) -> u64 {
        self.id
    }

    /// 已提交场景里一个元素锚点的可见性读数。
    ///
    /// 与 `ResolvedPlacement::anchor_visible()` 使用同一份有效裁剪与同一条
    /// 轴规则：正尺寸轴要求正长度交集，零尺寸轴按点落在非空裁剪内。它只回答
    /// 锚点是否仍在自己的有效视口内，不是通用像素可见性 API。
    pub fn anchor_visibility(&self, anchor: NodeId) -> AnchorVisibility {
        if let Some(element) = self.node(anchor) {
            if !element.resolved_style().is_css_visible() {
                return AnchorVisibility::Hidden;
            }
            let clip_aabb = self.property_trees.clips.get(element.clip_id).world_aabb;
            return if compute_anchor_visible(element.target_visual_bounds(), clip_aabb) {
                AnchorVisibility::Visible
            } else {
                AnchorVisibility::Clipped
            };
        }
        if self.hidden_overlay_nodes.contains(&anchor) {
            AnchorVisibility::Hidden
        } else {
            AnchorVisibility::Missing
        }
    }

    /// 某个 overlay 根的解析放置；其他节点或关闭的 overlay 返回 `None`。
    pub fn placement(&self, id: NodeId) -> Option<ResolvedPlacement> {
        self.node(id).and_then(SceneElement::placement)
    }

    /// 锚定 overlay 的箭头几何；`size` 是箭头沿边缘的宽度。
    ///
    /// 箭头基部中心挂在朝向锚点的最终边缘上，瞄准锚点矩形中心并被夹在
    /// 边缘内；翻转与交叉轴 clamp 之后仍指向锚点。未锚定的静态浮层、锚点
    /// 已滚出 viewport、非 overlay 节点或无效尺寸返回 `None`。箭头只服务
    /// 绘制，不参与布局、命中、damage 或 UIA 边界。
    pub fn overlay_arrow(&self, id: NodeId, size: f32) -> Option<PlacementArrow> {
        let element = self.node(id)?;
        let placement = element.placement()?;
        if !placement.anchor_visible() {
            return None;
        }
        let anchor = placement.anchor_rect()?;
        let center = overlay::arrow_center(
            placement.side(),
            element.rect(),
            anchor,
            size,
            placement.arrow_padding(),
        )?;
        Some(PlacementArrow::new(placement.side(), center))
    }

    /// 与视口相交的元素，按与 [`Scene::elements`] 相同的绘制顺序。
    ///
    /// 离屏元素只存在于 [`Scene::elements`]；剔除按视口与 overlay 最终矩形
    /// 的交集过滤，不改变顺序。索引在场景构建时一次算好，绘制与命中都不再
    /// 扫描全部已提交元素。
    pub fn visible_elements(&self) -> impl Iterator<Item = &SceneElement> {
        self.visible
            .iter()
            .map(|index| &self.elements[*index as usize])
    }

    /// 进程内构建身份；绘制记录缓存与持久渲染目标事务用它确认准备结果仍对应同一份场景。
    pub const fn build_id(&self) -> u64 {
        self.id
    }

    /// 评估独立 FP16 HDR 子视觉候选资格并生成严格满足视觉层切片不变量的 [`VisualSlicePlan`]。
    ///
    /// 本方法只计算绘制所有权切片；完整 `Scene::display_list` 始终维持命中测试、UIA 与离屏读回的唯一权威。
    #[must_use]
    pub fn plan_visual_slices(
        &self,
        candidates: &[HdrOverlayCandidate],
        allow_slice_split: bool,
    ) -> VisualSlicePlan {
        visual_slices::plan_visual_slices_for_scene(self, candidates, allow_slice_split)
    }

    /// 组合合成器旋转离载与独立 FP16 HDR 子视觉构建统一绘制所有权计划 [`NativeVisualPlan`]。
    ///
    /// 该计划仅改变绘制所有权；命中测试、UIA、光标、IME 与离屏读回始终以完整 `Scene::display_list` 为唯一权威。
    #[must_use]
    pub fn build_native_visual_plan(
        &self,
        hdr_candidates: &[HdrOverlayCandidate],
        allow_slice_split: bool,
    ) -> NativeVisualPlan {
        native_visual_plan::build_native_visual_plan_for_scene(
            self,
            hdr_candidates,
            allow_slice_split,
        )
    }

    /// 本帧全部滚动容器共享句柄，供绘制记录缓存与 `Tier-1S` 滚动解耦零拷贝复用。
    pub(crate) fn scroll_containers_arc(&self) -> &Arc<Vec<ScrollContainer>> {
        &self.scroll_containers
    }

    /// 本帧场景的正交属性树集合（变换树、裁剪树、效果树）。
    pub(crate) fn property_trees(&self) -> &PropertyTrees {
        &self.property_trees
    }

    /// 共享句柄形式的正交属性树集合，供绘制帧缓存零拷贝引用。
    pub(crate) fn property_trees_arc(&self) -> &Arc<PropertyTrees> {
        &self.property_trees
    }

    /// 活跃展示列表项数量（不含末尾嫁接的退出 overlay 保留条目）。
    pub(crate) const fn live_display_item_count(&self) -> usize {
        self.live_display_item_count
    }

    /// 本帧按 CSS 2.2 Appendix E 最终顺序排列的分块展示列表。
    pub(crate) fn display_list(&self) -> &DisplayList {
        &self.display_list
    }

    /// 边框盒与视口相交的真实元素数（供命中与可见枚举使用；`display_list()` 另含伪元素盒、墨迹可见元素与滚动条）。
    pub(crate) fn visible_count(&self) -> usize {
        self.visible.len()
    }

    /// 窗口化 `For` 的行带几何，保持呈现顺序；没有窗口化 `For` 时为空。
    pub fn row_bands(&self) -> &[SceneRowBand] {
        &self.row_bands
    }

    /// 行带在所属容器已应用偏移下的挂载窗口（ADR-0011、ADR-0048）。
    ///
    /// 计算使用行带解析出的容器视口：元素滚动容器用自己的 padding box 高度与
    /// 垂直偏移，窗口根用整页视口与整页偏移。`first` 是视口顶端所在行，
    /// `count` 覆盖视口内的完整/部分行；视口完全越过行带末尾时仍返回最后
    /// 一行，给焦点与显露保留锚点。行带退化（行高非正、总行数为零）返回
    /// `None`。
    pub fn row_window_for(&self, band: SceneRowBand) -> Option<(usize, usize)> {
        row_window_for(band)
    }

    /// 最上层命中：窗口 overlay 层先于页面内容层，层内按活跃展示列表的 CSS 2.2 Appendix E 绘制顺序反向命中。
    ///
    /// 先将 `point` 通过元素累计世界变换的逆矩阵映回本地边框盒（拆分根的桶 4 前景项仅匹配自身前景内容盒），
    /// 再沿 `ClipTree` 校验所有祖先 `overflow`（含圆角与旋转）与 `clip-path`。奇异变换（如 `scale(0)`）、
    /// `visibility: hidden`、`pointer-events: none`、退出中的 overlay 与 `::before`/`::after` 伪元素不可命中；
    /// `opacity: 0` 仍保持可命中。
    pub fn hit_test(&self, point: Point) -> Option<NodeId> {
        let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        if !viewport.contains(point) {
            return None;
        }
        for idx in self
            .display_list
            .spatial_grid
            .query_point_rev(point, self.live_display_item_count)
        {
            let item = &self.display_list.items[idx as usize];
            if let DisplayPayload::Element { element: pe, part } = &item.payload
                && let Some(element) = self.element_item_hits_point(item, pe, *part, point)
            {
                return Some(element.id());
            }
        }
        None
    }

    /// 命中点下的元素链：最深命中 → 根；没有命中时返回 `None`。
    ///
    /// 每级携带当前帧可视化边界、本地盒尺寸、场景→本地逆仿射矩阵、裁剪与累计滚动偏移；
    /// 这是宿主构造指针载荷的瞬时几何，不是第二棵保留树。
    pub fn hit_chain(&self, point: Point) -> Option<HitChain> {
        let target = self.hit_test(point)?;
        let mut levels = Vec::new();
        let mut current = Some(target);
        while let Some(node) = current {
            let element = self.node(node)?;
            // 已应用的平移是内容原点与场景原点之差；同一元素的全部后代共享
            // 同一累计偏移，因此这里报告这一级边框盒的累计滚动。
            let x = element.content_rect.x - element.rect.x;
            let y = element.content_rect.y - element.rect.y;
            levels.push(HitChainLevel {
                node,
                rect: element.visual_bounds,
                local_size: (element.rect.width, element.rect.height),
                inv_world_transform: element.inv_world_transform_components(),
                clip: Some(self.property_trees.clips.get(element.clip_id).world_aabb),
                scroll_offset: y.round() as i32,
                scroll_x: x.round() as i32,
            });
            current = element.parent;
        }
        Some(HitChain { levels })
    }

    /// 指针位置与按键瞬态下应显示的光标。
    ///
    /// 命中规则与 [`Scene::hit_test`] 相同：窗口 overlay 层先于页面内容，
    /// 滚动条覆盖层不产生元素光标。`pointer_down` 为真时，抓取区域从
    /// [`Cursor::Grab`] 投影为 [`Cursor::Grabbing`]；没有命中、指针在视口外
    /// 或滚动条上时返回 [`Cursor::Default`]。
    ///
    /// 这是宿主唯一的光标解析入口：按键瞬态只是输入，解析仍只读取已提交的
    /// 场景与语义。
    pub fn cursor_at(&self, point: Point, pointer_down: bool) -> Cursor {
        if self.scrollbar_at(point).is_some() {
            return Cursor::Default;
        }
        self.hit_test(point)
            .and_then(|node| self.cursor_for(node, pointer_down))
            .unwrap_or_default()
    }

    /// 指定元素在指针按键瞬态下的光标；元素不在场景中或因 `visibility: hidden | collapse`
    /// 不可见时返回 `None`。
    ///
    /// 指针捕获期间宿主用捕获目标调用本方法，因此捕获目标在指针离开其
    /// 矩形后仍保持同一光标；元素失效或隐藏时宿主回退到默认光标（[`Cursor::Default`]）。
    pub fn cursor_for(&self, node: NodeId, pointer_down: bool) -> Option<Cursor> {
        self.node(node)
            .filter(|element| element.resolved_style().is_css_visible())
            .map(|element| {
                let cursor = element.cursor();
                if pointer_down {
                    cursor.pressed()
                } else {
                    cursor
                }
            })
    }

    /// 按绘制顺序排列的文本装饰：编辑 caret/selection/preedit 与
    /// `underline` / `line-through` 的逐行几何。
    pub fn decorations(&self) -> &[Decoration] {
        &self.decorations
    }

    /// 某个文本输入当前的 caret 矩形（只有聚焦时才存在，已应用元素累计世界变换）。
    pub fn caret(&self, node: NodeId) -> Option<Rect> {
        self.decorations
            .iter()
            .find(|decoration| decoration.node == node && decoration.kind == DecorationKind::Caret)
            .map(|decoration| decoration.rect)
    }

    /// 聚焦文本输入当前可见的 caret 世界边界（经元素世界变换并与含自身 `overflow` 的有效裁剪 AABB 求交；
    /// 处于不可见效果组或完全被裁剪时返回 `None`，供 IME 候选窗定位与测试复用）。
    pub fn caret_visual_bounds(&self, node: NodeId) -> Option<Rect> {
        let element = self.node(node)?;
        if self
            .property_trees
            .effects
            .is_effectively_invisible(element.effect_id)
        {
            return None;
        }
        let caret = self.caret(node)?;
        let clip_node = self.property_trees.clips.get(element.content_clip_id);
        if clip_node.is_empty {
            return None;
        }
        let clipped = intersect_rect(caret, clip_node.world_aabb);
        (clipped.width > 0.0 && clipped.height > 0.0).then_some(clipped)
    }

    /// 指定字符值偏移处可见的 caret 世界边界（经元素世界变换并与含自身 `overflow` 的有效裁剪 AABB 求交；
    /// 处于不可见效果组或完全被裁剪时返回 `None`，供 IME 组合起点候选窗定位）。
    pub fn caret_visual_bounds_at(&self, node: NodeId, value_index: usize) -> Option<Rect> {
        let element = self.node(node)?;
        if self
            .property_trees
            .effects
            .is_effectively_invisible(element.effect_id)
        {
            return None;
        }
        let caret = element.caret_at_value(value_index)?;
        let clip_node = self.property_trees.clips.get(element.content_clip_id);
        if clip_node.is_empty {
            return None;
        }
        let clipped = intersect_rect(caret, clip_node.world_aabb);
        (clipped.width > 0.0 && clipped.height > 0.0).then_some(clipped)
    }
}

/// 两个矩形的交集；没有正面积交集时返回零面积矩形。
fn intersect_rect(left: Rect, right: Rect) -> Rect {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let width = (left.right().min(right.right()) - x).max(0.0);
    let height = (left.bottom().min(right.bottom()) - y).max(0.0);
    Rect::new(x, y, width, height)
}

/// 两个矩形的并集。
fn union_rect(left: Rect, right: Rect) -> Rect {
    let x = left.x.min(right.x);
    let y = left.y.min(right.y);
    Rect::new(
        x,
        y,
        left.right().max(right.right()) - x,
        left.bottom().max(right.bottom()) - y,
    )
}

/// ADR-0011 的行窗口公式：所属容器视口顶端所在行与视口内完整/部分行数。
///
/// `band` 携带的偏移、视口高度与容器内起点都来自同一次布局；根行带的
/// 偏移是整页偏移，元素行带是所属容器已应用并夹取后的偏移。
fn row_window_for(band: SceneRowBand) -> Option<(usize, usize)> {
    let row_height = band.row_height();
    let total = band.total_rows();
    if !row_height.is_finite() || row_height <= 0.0 || total == 0 {
        return None;
    }
    let local_top = band.offset() as f32 - band.local_top;
    let visible_end = local_top + band.viewport_height().max(0.0);
    let total_f = total as f32;
    let first = (local_top / row_height).floor().clamp(0.0, total_f) as usize;
    let end = (visible_end / row_height).ceil().clamp(0.0, total_f) as usize;
    Some(if end > first {
        (first, end - first)
    } else if first >= total {
        (total - 1, 1)
    } else {
        (first, 1)
    })
}

/// 把显示文本的字符偏移换算回编辑器 value 的字符偏移。
///
/// preedit 的长度与被替换的组合区间无关：显示文本是
/// `value[..start] + preedit + value[end..]`。preedit 之前的偏移不变，
/// 之后按 `end + (display - preedit.end)` 平移；preedit 内部（含空
/// preedit 的插入点）的点击夹到组合起点，preedit 末尾映射到 `end`。
fn value_index(
    display_index: usize,
    preedit: Option<CharRange>,
    composition: Option<(usize, usize)>,
) -> usize {
    let (Some(preedit), Some((start, end))) = (preedit, composition) else {
        return display_index;
    };
    if display_index < preedit.start() {
        display_index
    } else if display_index > preedit.end() {
        end + (display_index - preedit.end())
    } else if display_index == preedit.end() && preedit.end() > preedit.start() {
        end
    } else {
        start
    }
}

/// 文本输入这一帧的显示文本与显示映射。
pub(super) struct EditDisplay {
    /// 实际整形的文本：值 + preedit，密码模式按字符掩码，值空时是占位符。
    pub(super) text: String,
    /// preedit 在显示文本中的字符范围。
    pub(super) preedit: Option<CharRange>,
    /// 组合替换的值区间；与 `preedit` 一起把显示下标映射回值下标。
    pub(super) composition: Option<(usize, usize)>,
    /// 显示文本是占位符：它与值没有字符对应关系，所有 caret stop 回到 0。
    pub(super) placeholder: bool,
}

/// 密码掩码字符：每个源字符对应一个字形，显示下标与值下标保持一一对应。
const PASSWORD_MASK: char = '\u{2022}';

/// 按字符替换为密码掩码；preedit 与值以相同方式掩码，字符数不变。
///
/// 换行保留为换行：多行密码框仍按视觉行显示与滚动，caret 偏移也不变。
fn masked(text: &str) -> String {
    text.chars()
        .map(|scalar| match scalar {
            '\n' | '\r' => scalar,
            _ => PASSWORD_MASK,
        })
        .collect()
}

/// 组合中的显示文本在 value 的 base range 插入 preedit；运行时让 caret
/// 落在 preedit 末尾，因此起点由 caret 反推。
///
/// 密码模式的掩码逐字符替换、不改变字符数，caret/selection 与 UIA 的字符
/// 偏移仍与值一致；占位符不属于值，只在值空且没有组合时显示。
fn display_text(element: &SnapshotElement) -> EditDisplay {
    let value = element.text_value().unwrap_or("");
    let password = element.password();
    let shown_value = if password {
        masked(value)
    } else {
        value.to_owned()
    };
    let Some(edit) = element.edit() else {
        return EditDisplay {
            text: shown_value,
            preedit: None,
            composition: None,
            placeholder: false,
        };
    };
    let Some(preedit) = edit.preedit() else {
        let placeholder = value.is_empty() && element.placeholder().is_some();
        return EditDisplay {
            text: if placeholder {
                element.placeholder().unwrap_or_default().to_owned()
            } else {
                shown_value
            },
            preedit: None,
            composition: None,
            placeholder,
        };
    };
    let chars = value.chars().count();
    let shown_preedit = if password {
        masked(preedit)
    } else {
        preedit.to_owned()
    };
    let preedit_chars = shown_preedit.chars().count();
    let (start, end) = edit
        .composition()
        .unwrap_or((edit.caret().saturating_sub(preedit_chars), edit.caret()));
    let start = start.min(chars);
    let end = end.max(start).min(chars);
    let mut display = String::with_capacity(shown_value.len() + shown_preedit.len());
    display.push_str(&shown_value[..byte_at(&shown_value, start)]);
    display.push_str(&shown_preedit);
    display.push_str(&shown_value[byte_at(&shown_value, end)..]);
    EditDisplay {
        text: display,
        preedit: Some(CharRange::new(start, start + preedit_chars)),
        composition: Some((start, end)),
        placeholder: false,
    }
}

fn byte_at(value: &str, char_offset: usize) -> usize {
    value
        .char_indices()
        .nth(char_offset)
        .map_or(value.len(), |(byte, _)| byte)
}
