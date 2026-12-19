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
mod caret;
mod cascade_bands;
mod cascade_bridge;
mod cascade_bridge_conv;
mod cascade_invalidation;
mod cascade_tree;
mod conditions;
mod damage;
mod defaults;
mod error;
mod hover_stability;
mod interaction;
mod layout;
mod motion;
mod motion_transform;
mod overlay;
mod paint_visuals;
mod placement;
mod pseudo;
mod retained;
mod scroll;
mod stacking;
mod style;
mod style_interp;
mod view;

pub use caret::CaretMotion;
pub use damage::Damage;
pub use error::SceneError;
pub use hover_stability::{
    HoverConvergence, HoverConvergenceKey, HoverConvergenceOutcome, HoverOscillationDiagnostic,
};
pub use interaction::{InteractionPaths, SceneEnv};
pub use motion::{MOTION_FRAME_INTERVAL, Ticker};
pub use overlay::{AnchorVisibility, PlacementArrow, ResolvedPlacement};
pub(crate) use paint_visuals::{DynamicColorOverride, IconPaint, PaintVisuals};
pub use placement::{AnchorAlign, AnchorSide, PhysicalAlign, PhysicalSide};
pub(crate) use pseudo::PaintKey;
pub use pseudo::{PseudoSceneElement, PseudoSlot};
pub use scroll::{ScrollAxis, ScrollContainer, ScrollOffset};
pub use stacking::SceneLayer;
use std::sync::Arc;
pub use style::{PaintTransition, ResolvedStyle, Shadow};
pub(crate) use style_interp::effective_decoration_flags;
pub use view::{PresentationApply, PresentationView};

pub(crate) use motion::PaintMatrix;

// `LayoutStats` 在场景模块内定义，与其他场景类型一起从 crate 根导出。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use zenui_presentation::{NodeId, PresentationDelta, PresentationSnapshot, SnapshotElement};
use zenui_style::{Cursor, Direction};

use crate::assets::{TextAssetError, TextAssets};
use crate::gpu::RenderPalette;
use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect, Viewport};
use crate::paint::Scrollbar;
use crate::text::{CharRange, TextShaper};

use self::motion::Motion;
use self::overlay::anchor_visible as compute_anchor_visible;

/// 场景缓存键：快照 revision、宿主环境代际与交互路径代际。
///
/// 三者独立：外观走快照 revision，系统偏好/DPI/滚动/焦点 modality 走环境
/// 代际，hover/press/focus 路径走交互代际。快照未变时环境变化仍必须重建
/// 场景与无障碍几何。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneKey {
    snapshot_revision: u64,
    env_generation: u64,
    interaction_generation: u64,
}

impl SceneKey {
    /// 由构建本次场景的三个代际组成。
    pub const fn new(
        snapshot_revision: u64,
        env_generation: u64,
        interaction_generation: u64,
    ) -> Self {
        Self {
            snapshot_revision,
            env_generation,
            interaction_generation,
        }
    }

    /// 构建本次场景的已发布快照 revision。
    pub const fn snapshot_revision(self) -> u64 {
        self.snapshot_revision
    }

    /// 构建本次场景时的宿主环境代际。
    pub const fn env_generation(self) -> u64 {
        self.env_generation
    }

    /// 构建本次场景时的交互路径代际。
    pub const fn interaction_generation(self) -> u64 {
        self.interaction_generation
    }
}

/// 一个已提交元素的绝对逻辑几何与内建视觉。
#[derive(Clone, Debug)]
pub struct SceneElement {
    id: NodeId,
    parent: Option<NodeId>,
    tag: &'static str,
    rect: Rect,
    /// 该元素实际生效的裁剪（场景坐标）：视口、祖先滚动容器 padding box 与
    /// intrinsic overlay 最终矩形的交集；自身 overflow 只裁剪其内容。
    clip: Rect,
    /// 未平移的内容坐标边框盒；绘制记录与行带几何使用。
    content_rect: Rect,
    visual: Visual,
    resolved: ResolvedStyle,
    layer: SceneLayer,
    disabled: bool,
    hovered: bool,
    pointer_pressed: bool,
    focused: bool,
    /// 已解析的光标：声明值、角色/固有默认、祖先继承与禁用覆盖的结果。
    cursor: Cursor,
    text: Vec<TextRun>,
    caret_stops: Option<Vec<CaretStop>>,
    /// 显示映射下的词区间（值字符偏移，半开、按逻辑顺序）。空白与硬换行
    /// 不属于任何词；截断后的隐藏后缀不产生词。非文本输入或空值时为 `None`。
    word_ranges: Option<Box<[(usize, usize)]>>,
    placement: Option<ResolvedPlacement>,
    /// 元素矩形不参与指针命中；子元素仍然正常命中。
    hit_transparent: bool,
    icon: Option<IconElement>,
    image: Option<ImageElement>,
    /// 绘制变换、阴影与外轮廓之后的保守可视范围（场景坐标）。
    ///
    /// 只服务 damage 与诊断：命中、辅助功能边界与滚动始终读取 [`Self::rect`]
    /// 与 [`Self::clip`]。
    paint_bounds: Rect,
}

/// 显示文本的一个字符边界；`value_index` 已换算回编辑器的字符偏移。
#[derive(Clone, Copy, Debug)]
struct CaretStop {
    value_index: usize,
    caret: Rect,
}

impl SceneElement {
    /// 稳定的 Node ID；重新挂载才产生新身份。
    pub const fn id(&self) -> NodeId {
        self.id
    }

    /// 父元素身份；根元素的父级是结构节点而不是元素，因此为 `None`。
    pub const fn parent(&self) -> Option<NodeId> {
        self.parent
    }

    /// 已提交的 intrinsic 名称。
    pub const fn tag(&self) -> &'static str {
        self.tag
    }

    /// 绝对逻辑矩形，包含边框盒；未被自身裁剪。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// 该元素实际生效的裁剪（场景坐标）。
    ///
    /// 窗口根的裁剪是视口；嵌套滚动容器把它的 padding box 并入后代裁剪，
    /// intrinsic overlay 把最终矩形并入自己的子树。命中、UIA 边界与脏矩形
    /// 都读取这份裁剪。
    pub const fn clip(&self) -> Rect {
        self.clip
    }

    /// 与裁剪相交后的可见矩形；完全被裁掉时面积为 0。
    pub fn clipped_rect(&self) -> Rect {
        intersect_rect(self.rect, self.clip)
    }

    /// 绘制变换、阴影与外轮廓之后的保守可视范围（场景坐标）。
    ///
    /// damage 使用它覆盖旋转、缩放、平移与阴影越出边框盒的像素；命中、
    /// 焦点显露、滚动与辅助功能边界仍读取 [`Self::rect`] 与 [`Self::clip`]。
    pub const fn paint_bounds(&self) -> Rect {
        self.paint_bounds
    }

    /// 未平移的内容坐标边框盒；滚动不改变它。
    ///
    /// 与 [`SceneRowBand::top`] 使用同一坐标系，宿主用它把元素对应到行带的
    /// 行号，而不叠加窗口根的整页偏移。
    pub const fn content_rect(&self) -> Rect {
        self.content_rect
    }

    /// 后端应绘制的内建视觉。
    pub const fn visual(&self) -> Visual {
        self.visual
    }

    /// class 声明解析后的绘制值。
    pub const fn resolved_style(&self) -> ResolvedStyle {
        self.resolved
    }

    /// 元素最终进入的窗口层；overlay 根的整棵子树都是 [`SceneLayer::Overlay`]。
    pub const fn layer(&self) -> SceneLayer {
        self.layer
    }

    /// overlay 根的解析放置；其他元素为 `None`。
    ///
    /// 矩形与 [`SceneElement::rect`] 一致；本值补充放置边、对齐、锚点矩形、
    /// 可用尺寸与 transform origin，供样式、动画与行为层读取。
    pub const fn placement(&self) -> Option<ResolvedPlacement> {
        self.placement
    }

    pub(super) const fn set_placement(&mut self, placement: ResolvedPlacement) {
        self.placement = Some(placement);
    }

    /// 元素是否只让子树参与指针命中；`hit-transparent` 的已提交结果。
    ///
    /// 为 `true` 时元素自身的矩形不是命中目标，指针继续查找更早绘制的
    /// 内容；子元素仍然正常命中。绘制、层叠与辅助功能边界不受影响。
    pub const fn hit_transparent(&self) -> bool {
        self.hit_transparent
    }

    /// 该元素在快照中是否 disabled。
    pub const fn disabled(&self) -> bool {
        self.disabled
    }

    /// 该元素是否持有快照焦点。
    pub const fn focused(&self) -> bool {
        self.focused
    }

    /// 该元素是否是 `SceneEnv` 里当前悬停的节点。
    pub const fn hovered(&self) -> bool {
        self.hovered
    }

    /// 该元素是否是 `SceneEnv` 里当前按住的节点。
    pub const fn pointer_pressed(&self) -> bool {
        self.pointer_pressed
    }

    /// 指针悬停在该元素上时应显示的语义光标。
    ///
    /// 这是已提交状态的解析结果：显式 `cursor-*` class 优先于角色/固有默认；
    /// 没有自身声明时沿用最近祖先的解析值。禁用控件及其子树解析为
    /// [`Cursor::NotAllowed`]；`Grab` 是否显示为 `Grabbing` 由指针按键瞬态
    /// 的投影决定，见 [`Scene::cursor_at`]。
    pub const fn cursor(&self) -> Cursor {
        self.cursor
    }

    /// 绘制在该元素盒内的文本 run，包含按钮标题等裸文本子节点。
    ///
    /// 元素完全在 viewport 外时为空；几何和样式仍可查询。
    pub fn text(&self) -> &[TextRun] {
        &self.text
    }

    /// 图标叶节点的字形与放置；其他元素返回 `None`。
    ///
    /// `icon().rect()` 是去掉边框与内边距后的内容盒，坐标系与
    /// [`SceneElement::rect`] 相同（已按滚动偏移平移）。
    pub fn icon(&self) -> Option<&IconElement> {
        self.icon.as_ref()
    }

    /// 图像叶节点的内容盒、目标矩形与适配/对齐；其他元素返回 `None`。
    ///
    /// `image().content_rect()` 是去掉边框与内边距后的内容盒，绘制裁剪到它；
    /// `image().rect()` 是按 fit 缩放后的目标矩形，`cover` 与 `none` 时可能
    /// 超出内容盒。坐标系与 [`SceneElement::rect`] 相同（已按滚动偏移平移）。
    pub fn image(&self) -> Option<&ImageElement> {
        self.image.as_ref()
    }

    /// 文本输入内离 `point` 最近的字符边界；其他元素返回 `None`。
    ///
    /// 组合中的 preedit 不属于 value，落在 preedit 内的点击夹到组合起点。
    pub fn caret_index(&self, point: Point) -> Option<usize> {
        let stops = self.caret_stops.as_ref()?;
        stops
            .iter()
            .min_by(|left, right| {
                caret_distance(left.caret, point).total_cmp(&caret_distance(right.caret, point))
            })
            .map(|stop| stop.value_index)
    }

    /// 值偏移处的 caret 几何；组合窗口用它对齐 preedit 起点。
    pub fn caret_at_value(&self, value_index: usize) -> Option<Rect> {
        self.caret_stops
            .as_ref()?
            .iter()
            .filter(|stop| stop.value_index == value_index)
            .map(|stop| stop.caret)
            .min_by(|left, right| left.x.total_cmp(&right.x))
    }
}

fn caret_distance(caret: Rect, point: Point) -> f32 {
    let dx = point.x - caret.x;
    let dy = if point.y < caret.y {
        caret.y - point.y
    } else if point.y > caret.bottom() {
        point.y - caret.bottom()
    } else {
        0.0
    };
    dx * dx + dy * dy
}

/// 一次命中的元素层级；路径按“最深命中 → 根”排列。
///
/// `rect` 是已平移到场景坐标的边框盒；`clip` 是这一级实际生效的裁剪
/// （视口、祖先滚动容器 padding box 与 intrinsic overlay 最终矩形的交集）；
/// `scroll_offset` 与 `scroll_x` 是这一级内容已经应用的垂直/水平滚动偏移。
/// 宿主把它换算成 `zenui_view::HitPath` 交给 runtime，场景本身不保留指针状态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitChainLevel {
    node: NodeId,
    rect: Rect,
    clip: Option<Rect>,
    scroll_offset: i32,
    scroll_x: i32,
}

impl HitChainLevel {
    /// 这一级的元素身份。
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 这一级的已提交窗口逻辑矩形。
    pub const fn rect(self) -> Rect {
        self.rect
    }

    /// 这一级实际生效的裁剪矩形。
    pub const fn clip(self) -> Option<Rect> {
        self.clip
    }

    /// 这一级边框盒已经应用的垂直滚动偏移（逻辑像素）。
    pub const fn scroll_offset(self) -> i32 {
        self.scroll_offset
    }

    /// 这一级边框盒已经应用的水平滚动偏移（逻辑像素）。
    pub const fn scroll_x_offset(self) -> i32 {
        self.scroll_x
    }
}

/// 一次命中的完整路径；最深命中在前。
#[derive(Clone, Debug, PartialEq)]
pub struct HitChain {
    levels: Vec<HitChainLevel>,
}

impl HitChain {
    /// 全部层级，最深命中在前。
    pub fn levels(&self) -> &[HitChainLevel] {
        &self.levels
    }

    /// 最深命中元素。
    pub fn target(&self) -> Option<NodeId> {
        self.levels.first().map(|level| level.node)
    }

    /// 路径是否为空。
    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }
}

/// 后端为该元素绘制哪一种内建视觉。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visual {
    /// `view` 与 `form` 容器。
    Container,
    /// `text` 元素；内容在 [`SceneElement::text`]。
    Text,
    /// `button`；`pressed` 来自类型化语义（旧名 `aria:pressed`）。
    Button {
        /// 该按钮当前是否处于按下/选中状态。
        pressed: bool,
    },
    /// `checkbox`；盒是绝对逻辑几何中的 16×16 方块。
    Checkbox {
        /// 已提交的勾选状态。
        checked: bool,
    },
    /// `text-input`；文本、caret 与 selection 反映本地编辑状态。
    TextInput,
    /// `icon`；字形、内容盒与镜像标记见 [`SceneElement::icon`]。
    Icon,
    /// `image`；内容盒、目标矩形与占位标记见 [`SceneElement::image`]。
    Image,
}

/// 一个已整形的绝对坐标 glyph run。
///
/// 相等性用于绘制记录复用：未变化的 run 必须逐位相同，因此字体句柄、
/// 字号、variation、baseline、彩色格式与每个字形位置都参与比较。彩色格式
/// 由字体表目录派生，同一个字体缓存内不会变化；它进入 run 身份是为了让
/// 绘制记录不会跨不同字体资产复用，并在调试与测试中显式报告绘制路径。
#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    font: parley::FontData,
    font_size: f32,
    normalized_coords: Vec<i16>,
    baseline: f32,
    glyphs: Vec<PositionedGlyph>,
    skew_degrees: f32,
    color_format: crate::text::ColorGlyphFormat,
}

impl TextRun {
    pub(crate) fn new(
        font: parley::FontData,
        font_size: f32,
        normalized_coords: Vec<i16>,
        baseline: f32,
        glyphs: Vec<PositionedGlyph>,
        skew_degrees: f32,
    ) -> Self {
        let color_format = crate::text::classify_color_glyphs(&font);
        let skew_degrees = if !skew_degrees.is_finite() || skew_degrees.abs() < 1e-4 {
            0.0
        } else {
            skew_degrees.clamp(
                -crate::text::MAX_SYNTHETIC_OBLIQUE_DEG,
                crate::text::MAX_SYNTHETIC_OBLIQUE_DEG,
            )
        };
        Self {
            font,
            font_size,
            normalized_coords,
            baseline,
            glyphs,
            skew_degrees,
            color_format,
        }
    }

    /// 字体合成倾斜角度（度，`0.0` 表示无合成倾斜，由 Parley `synthesis().skew()` 传入）。
    pub const fn skew_degrees(&self) -> f32 {
        self.skew_degrees
    }

    /// 该 run 使用的字体句柄。
    pub const fn font(&self) -> &parley::FontData {
        &self.font
    }

    /// 该 run 的字号（逻辑像素）。
    pub const fn font_size(&self) -> f32 {
        self.font_size
    }

    /// 可变字体的 normalized coords。
    pub fn normalized_coords(&self) -> &[i16] {
        &self.normalized_coords
    }

    /// run 的基线绝对 y 坐标。
    pub const fn baseline(&self) -> f32 {
        self.baseline
    }

    /// 绝对坐标下的已定位字形。
    pub fn glyphs(&self) -> &[PositionedGlyph] {
        &self.glyphs
    }

    /// 该 run 的字体声明的彩色字形格式。
    ///
    /// 分类只读字体表目录；它不改变 run 的字形、位置、caret、selection 或
    /// 辅助功能偏移，只决定绘制层尝试 COLR、位图还是轮廓。
    pub const fn color_glyph_format(&self) -> crate::text::ColorGlyphFormat {
        self.color_format
    }
}

/// 绝对逻辑坐标下的一个字形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    /// 字体内的 glyph ID。
    pub id: u32,
    /// 字形原点的绝对 x 坐标。
    pub x: f32,
    /// 字形原点的绝对 y 坐标。
    pub y: f32,
    /// 该字形的前进宽度。
    pub advance: f32,
}

/// 场景中的文本几何装饰：编辑状态与 `underline` / `line-through` 声明。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecorationKind {
    /// 输入获得焦点时的 caret。
    Caret,
    /// 非折叠 selection 的高亮。
    Selection,
    /// 组合中 preedit 的下划线。
    PreeditUnderline,
    /// Alt 助记符字符的下划线；只在 `SceneEnv` 声明助记符可见时出现。
    AccessKey,
    /// `underline` 声明的下划线。
    Underline,
    /// `overline` 声明的上划线。
    Overline,
    /// `line-through` 声明的删除线。
    Strikethrough,
}

/// caret、selection 或 preedit 下划线的一角。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decoration {
    node: NodeId,
    kind: DecorationKind,
    rect: Rect,
}

impl Decoration {
    /// 装饰所属的文本输入。
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 装饰类别。
    pub const fn kind(self) -> DecorationKind {
        self.kind
    }

    /// 装饰的绝对逻辑矩形。
    pub const fn rect(self) -> Rect {
        self.rect
    }
}

/// 一个可见元素的绘制记录载荷；坐标全部是未平移的内容坐标（ADR-0010）。
///
/// 场景发射时与 [`SceneElement`] 在同一遍遍历中产出：`SceneElement` 保留
/// 已平移的公开几何，这里保留绘制与绘制记录比较所需的输入。滚动只改变
/// 绘制时应用的偏移，不改变这些值，因此滚动不会重写绘制记录。
///
/// 相等性定义“绘制输出相同”：字段覆盖背景、边框、装饰、文本与 caret 的
/// 全部输入。位置移动、颜色角色或字形变化都会使记录重建；记录本身不解析
/// 调色板，颜色角色在编码时按当前调色板解析。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintElement {
    /// 绘制记录的唯一增量身份（区分真实元素与其 `::before`/`::after` 合成盒）。
    pub(crate) paint_key: PaintKey,
    /// 归属的真实元素 `NodeId`（伪元素记录携带源元素 ID）。
    pub(crate) id: NodeId,
    /// 元素边框盒；内容坐标。
    pub(crate) rect: Rect,
    /// 该记录可能覆盖的范围：边框盒并上字形与装饰的越界部分；内容坐标。
    pub(crate) bounds: Rect,
    pub(crate) visual: Visual,
    pub(crate) resolved: ResolvedStyle,
    /// 稀疏 S03 扩展绘制属性（渐变、逐角圆角、逐边边框、内阴影、文本阴影/装饰等）。
    pub(crate) paint_visuals: Option<Arc<PaintVisuals>>,
    /// 布局求值后的内边距 `[top, right, bottom, left]`（供 `background-origin/clip: content-box`）。
    pub(crate) padding: [f32; 4],
    pub(crate) disabled: bool,
    pub(crate) hovered: bool,
    pub(crate) pointer_pressed: bool,
    /// 当前绘制的文本是否为 `<text-input>` 占位符（决定是否应用 `::placeholder` 文本覆写）。
    pub(crate) is_placeholder_text: bool,
    /// selection 与 preedit 下划线，按绘制顺序；内容坐标。
    pub(crate) decorations: Vec<(DecorationKind, Rect)>,
    /// 该元素盒内的字形 run；内容坐标。
    pub(crate) text: Vec<TextRun>,
    /// 聚焦输入的 caret；是否绘制由场景级可见性在编码时决定，内容坐标。
    pub(crate) caret: Option<Rect>,
    /// 图标字形与放置；内容坐标，滚动只改变编码时的平移。
    pub(crate) icon: Option<IconElement>,
    /// 图像内容与放置；内容坐标，滚动只改变编码时的平移。
    pub(crate) image: Option<ImageElement>,
    /// `frame="window"` 的 overlay 根：铺满客户区的定位层。
    ///
    /// 定位层不铺 intrinsic 容器表面色，否则会盖住整个页面；模态面板因此
    /// 只剩背板压暗，非模态 drawer 直接挡住页面。
    pub(crate) window_frame_overlay: bool,
}

/// 一个可见元素的绘制载荷：未平移内容坐标的记录、这一帧的内容→场景平移
/// 与有效裁剪。
///
/// 平移与裁剪随滚动变化，但不进入绘制记录的内容相等性；记录本身仍按内容
/// 复用，滚动只改变编码时应用的偏移。
#[derive(Clone, Debug)]
pub(crate) struct PaintEntry {
    pub(crate) element: PaintElement,
    /// 内容坐标到场景坐标的仿射变换；包含滚动平移、元素自身与祖先的绘制
    /// 变换以及 overlay 进出场。
    pub(crate) transform: PaintMatrix,
    pub(crate) clip: Rect,
}

impl PaintEntry {
    pub(crate) const fn key(&self) -> PaintKey {
        self.element.paint_key
    }

    pub(crate) const fn owner_id(&self) -> NodeId {
        self.element.paint_key.owner_id()
    }
}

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
    full_rebuilds: u32,
}

impl LayoutStats {
    pub(super) const fn incremental(nodes_recomputed: u64, styles_resolved: u64) -> Self {
        Self {
            nodes_recomputed,
            styles_resolved,
            full_rebuilds: 0,
        }
    }

    pub(super) const fn full(nodes_recomputed: u64, styles_resolved: u64) -> Self {
        Self {
            nodes_recomputed,
            styles_resolved,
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

    /// 本次构建是否丢弃保留布局并全量重建；0 或 1。
    pub const fn full_rebuilds(self) -> u32 {
        self.full_rebuilds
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
}

impl SceneCache {
    /// 创建一个空的文本布局缓存。
    #[must_use]
    pub fn new() -> Self {
        Self {
            shaper: TextShaper::new(),
            layout: None,
            motion: Motion::new(),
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
        })
    }

    /// 本缓存的确定性动画时钟。
    pub const fn ticker(&self) -> Ticker {
        self.motion.ticker()
    }

    /// 推进动画时钟；宿主在两次场景构建之间调用。
    ///
    /// 时钟只影响动画中间帧：布局、命中、滚动与辅助功能几何不读取它。
    /// 空闲时调用不产生任何变化，下一次构建报告 [`Scene::is_animating`] 为假。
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
    scroll_containers: Vec<ScrollContainer>,
    /// 覆盖式滚动条（根在前），按发射顺序；命中反向读取。
    scrollbars: Vec<Scrollbar>,
    elements: Vec<SceneElement>,
    /// 仅参与布局与绘制的合成伪元素盒（`::before` / `::after`），不进入 `elements`、命中或 UIA。
    pseudo_elements: Vec<PseudoSceneElement>,
    /// 与视口相交的元素在 `elements` 中的下标，按绘制顺序。
    ///
    /// 绘制与命中只遍历这份索引；`elements` 仍保留全部已提交元素，供
    /// Node 查询与未来的辅助功能树使用。
    visible: Vec<u32>,
    /// 可见元素的绘制记录载荷，按绘制顺序排列（含 `::before`/`::after` 合成伪元素盒及
    /// 边框盒离屏但外阴影/外轮廓/文本特效落入视口的墨迹可见元素）；内容坐标加这一帧的平移与裁剪。
    ///
    /// 每条记录以 [`PaintKey`] 唯一标识。宿主把它们与上次成功呈现的记录比较，产出 damage
    /// 并复用未变化的记录。
    paint: Vec<PaintEntry>,
    /// 窗口化 `For` 的行带几何，保持挂载顺序。
    row_bands: Vec<SceneRowBand>,
    decorations: Vec<Decoration>,
    caret_visible: bool,
    /// 本次构建的布局计数；保留布局与全量重建共用同一份场景结构。
    layout_stats: LayoutStats,
    /// 是否存在需要下一帧的动画（paint 过渡、overlay 进入或退出）。
    animating: bool,
    /// 有活动动画时的下一帧延迟；空闲时为 `None`。
    frame_delay: Option<Duration>,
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
    hidden_overlay_nodes: HashSet<NodeId>,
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
    /// `to_revision` 等于快照 revision）。连续 delta 只重排实际改变布局输入
    /// 的子树；缺失、断档、与保留树无法逐键对应、根 key 序列、viewport
    /// （含窗口 scale）或文本缩放变化时丢弃保留布局全量重建。两种路径发射
    /// 同一份完整场景；计数见 [`Scene::layout_stats`]。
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

    /// 构建该场景的 viewport；scale 未参与布局。
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// 是否存在需要后续帧的动画。
    ///
    /// 为真时宿主应推进 [`SceneCache::advance`] 并按 [`Scene::frame_delay`]
    /// 安排下一帧；动画完成、减少动态或高对比度下为假，宿主可以停止调度。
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
    }

    /// 本次场景的全部滚动容器，窗口根在前，其余按发射顺序。
    pub fn scroll_containers(&self) -> &[ScrollContainer] {
        &self.scroll_containers
    }

    /// 按容器元素身份查找滚动度量；`None` 表示窗口根。
    pub fn scroll_container(&self, node: Option<NodeId>) -> Option<&ScrollContainer> {
        self.scroll_containers
            .iter()
            .find(|container| container.node() == node)
    }

    /// 覆盖式滚动条的绘制顺序（根在前，内层/后发射的容器在后）。
    pub fn scrollbars(&self) -> &[Scrollbar] {
        &self.scrollbars
    }

    /// 指针下的滚动条；后绘制的覆盖层优先。
    pub fn scrollbar_at(&self, point: Point) -> Option<Scrollbar> {
        self.scrollbars
            .iter()
            .rev()
            .copied()
            .find(|bar| bar.hit(point))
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

    /// 把 `node` 显露到视口内所需的目标矩形。
    ///
    /// caret 几何优先；没有 caret 时使用该节点非折叠 selection 装饰的并集；
    /// 两者都没有时使用元素未裁剪的边框盒。目标矩形是场景坐标，已按当前
    /// 偏移平移；越界与夹取由 [`Scene::scroll_offsets_to_reveal`] 负责。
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
        Some(selection.unwrap_or_else(|| element.rect()))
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
        let Some(element) = self.node(node) else {
            return Vec::new();
        };
        let mut rect = self.reveal_rect_for(node).unwrap_or_else(|| element.rect());
        let overlay = element.layer() == SceneLayer::Overlay;
        let mut changes = Vec::new();
        // 文本输入的文本是它自己的滚动内容：caret/selection 先在输入自己的
        // 容器里显露，再沿祖先链继续。普通元素不把自身边框盒当作自己的滚动
        // 目标，只有编辑位置才算。
        if self.is_edit_reveal_target(node)
            && let Some(container) = self.scroll_container(Some(node))
        {
            let next = reveal_container(container, rect);
            if next.offset() != container.offset() {
                let delta_x = next.offset().x() - container.offset().x();
                let delta_y = next.offset().y() - container.offset().y();
                changes.push((Some(node), next.offset()));
                rect = Rect::new(
                    rect.x - delta_x as f32,
                    rect.y - delta_y as f32,
                    rect.width,
                    rect.height,
                );
            }
        }
        let mut current = element.parent();
        while let Some(id) = current {
            let Some(parent) = self.node(id) else {
                break;
            };
            if boundary.is_none() && overlay && parent.layer() != SceneLayer::Overlay {
                // 与滚轮链同一条 overlay 边界：层内元素不显露到页面容器。
                break;
            }
            if let Some(container) = self.scroll_container(Some(id)) {
                let next = reveal_container(container, rect);
                if next.offset() != container.offset() {
                    let delta_x = next.offset().x() - container.offset().x();
                    let delta_y = next.offset().y() - container.offset().y();
                    changes.push((Some(id), next.offset()));
                    rect = Rect::new(
                        rect.x - delta_x as f32,
                        rect.y - delta_y as f32,
                        rect.width,
                        rect.height,
                    );
                }
            }
            if boundary == Some(id) {
                // 模态作用域根是显露的上界：背景容器与窗口根不参与滚动。
                return changes;
            }
            current = parent.parent();
        }
        if boundary.is_some() {
            // 目标不在边界子树内：背景 inert，显式显露不改变任何偏移。
            return Vec::new();
        }
        if !overlay && let Some(container) = self.scroll_container(None) {
            let next = reveal_container(container, rect);
            if next.offset() != container.offset() {
                changes.push((None, next.offset()));
            }
        }
        changes
    }

    /// 节点的显露目标是编辑位置（caret 或非折叠 selection）。
    ///
    /// 只有编辑位置允许滚动元素自己的内部容器；元素边框盒显露仍只看祖先。
    fn is_edit_reveal_target(&self, node: NodeId) -> bool {
        self.caret(node).is_some()
            || self.decorations.iter().any(|decoration| {
                decoration.node == node && decoration.kind == DecorationKind::Selection
            })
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

    /// 场景中已生成的 `::before` 与 `::after` 伪元素盒，按绘制顺序排列。
    ///
    /// 伪元素盒参与布局、绘制与增量 damage，但绝不进入 [`Scene::elements`]、
    /// [`Scene::hit_test`] 或 UIA 辅助功能树。
    pub fn pseudo_elements(&self) -> &[PseudoSceneElement] {
        &self.pseudo_elements
    }

    /// 按源元素与伪元素槽位查找对应的只读伪元素盒；未生成时返回 `None`。
    pub fn pseudo_element(&self, owner: NodeId, slot: PseudoSlot) -> Option<&PseudoSceneElement> {
        self.pseudo_elements
            .iter()
            .find(|pseudo| pseudo.owner() == owner && pseudo.slot() == slot)
    }

    /// 按 Node ID 查找场景元素；离屏元素同样可查询。
    pub fn node(&self, id: NodeId) -> Option<&SceneElement> {
        self.elements.iter().find(|element| element.id == id)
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
            return if compute_anchor_visible(element.rect(), element.clip()) {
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

    /// 进程内构建身份；绘制记录缓存用它确认准备结果仍对应同一份场景。
    pub(crate) const fn build_id(&self) -> u64 {
        self.id
    }

    /// 当前帧需绘制的元素与合成伪元素盒记录（以 [`PaintKey`] 标识，按绘制顺序排列）。
    pub(crate) fn paint_elements(&self) -> &[PaintEntry] {
        &self.paint
    }

    /// 边框盒与视口相交的真实元素数（供命中与可见枚举使用；`paint_elements()` 另含伪元素盒与墨迹可见元素）。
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

    /// 最上层命中：窗口 overlay 层先于页面内容层，层内后绘制的元素优先。
    ///
    /// 命中沿 [`Scene::visible_elements`] 的反向进行，与绘制共用同一顺序和
    /// 半开区间。`point` 是场景坐标；视口外的点始终返回 `None`，即使平移后
    /// 的内容几何覆盖该点。视口内的点只可能落在与视口相交的元素上，因此
    /// 只扫描可见索引，结果与全量反向扫描一致。intrinsic overlay 子树的
    /// 命中同时受父 overlay 最终矩形限制，超出限制的溢出内容不可命中。
    pub fn hit_test(&self, point: Point) -> Option<NodeId> {
        let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        if !viewport.contains(point) {
            return None;
        }
        self.visible
            .iter()
            .rev()
            .map(|index| &self.elements[*index as usize])
            .find(|element| {
                !element.hit_transparent
                    && element.rect.contains(point)
                    && element.clip.contains(point)
            })
            .map(SceneElement::id)
    }

    /// 命中点下的元素链：最深命中 → 根；没有命中时返回 `None`。
    ///
    /// 每级携带平移后的窗口逻辑矩形、实际裁剪与已应用的滚动偏移；这是
    /// 宿主构造指针载荷的瞬时几何，不是第二棵保留树。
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
                rect: element.rect,
                clip: Some(element.clip),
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
        if self.scrollbars().iter().any(|bar| bar.hit(point)) {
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

    /// 某个文本输入当前的 caret 矩形（只有聚焦时才存在）。
    pub fn caret(&self, node: NodeId) -> Option<Rect> {
        self.decorations
            .iter()
            .find(|decoration| decoration.node == node && decoration.kind == DecorationKind::Caret)
            .map(|decoration| decoration.rect)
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

/// 一个容器对目标矩形的显露落点：逐轴最小移动并夹到内容范围。
fn reveal_container(container: &ScrollContainer, rect: Rect) -> ScrollContainer {
    let padding = container.padding_box();
    let mut offset = container.offset();
    if container.accepts_vertical() {
        offset = ScrollOffset::new(
            offset.x(),
            reveal_axis(
                offset.y(),
                container.max_offset().y(),
                padding.y,
                padding.bottom(),
                rect.y,
                rect.bottom(),
            ),
        );
    }
    if container.accepts_horizontal() {
        offset = ScrollOffset::new(
            reveal_axis(
                offset.x(),
                container.max_offset().x(),
                padding.x,
                padding.right(),
                rect.x,
                rect.right(),
            ),
            offset.y(),
        );
    }
    ScrollContainer::new(
        container.node(),
        container.border_box(),
        container.padding_box(),
        container.content_width(),
        container.content_height(),
        offset,
        container.max_offset(),
        container.overflow_x(),
        container.overflow_y(),
        container.scrollbar_width(),
        container.layer(),
    )
}

/// 单轴显露：目标在起点之前时对齐顶端（顶部优先），越过终点时对齐末端，
/// 分数几何向视口外取整，结果夹到 `[0, max]`。
fn reveal_axis(offset: i32, max: i32, start: f32, end: f32, rect_start: f32, rect_end: f32) -> i32 {
    let delta = if rect_start < start {
        rect_start.floor() as i32 - start.floor() as i32
    } else if rect_end > end {
        (rect_end - end).ceil() as i32
    } else {
        0
    };
    offset.saturating_add(delta).clamp(0, max)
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

#[cfg(test)]
mod tests {
    use super::{SceneRowBand, reveal_axis, row_window_for};

    fn make_band(top: f32, row_height: f32, total_rows: usize) -> SceneRowBand {
        SceneRowBand {
            key: 1,
            container: None,
            top,
            local_top: top,
            row_height,
            first_row: 0,
            total_rows,
            viewport_height: 700.0,
            offset: 0,
        }
    }

    fn window(band: SceneRowBand) -> Option<(usize, usize)> {
        row_window_for(band)
    }

    #[test]
    fn row_windows_cover_full_and_partial_rows_and_keep_an_anchor() {
        let band = make_band(0.0, 20.0, 100);
        assert_eq!(window(band), Some((0, 35)));
        assert_eq!(
            window(SceneRowBand {
                viewport_height: 20.0,
                ..band
            }),
            Some((0, 1))
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 10,
                viewport_height: 20.0,
                ..band
            }),
            Some((0, 2)),
            "a partial first row and a partial second row stay inside the viewport"
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 100,
                ..band
            }),
            Some((5, 35))
        );
        assert_eq!(
            window(SceneRowBand {
                offset: 5000,
                ..band
            }),
            Some((99, 1)),
            "past the end keeps the last row as an anchor"
        );
        assert_eq!(
            window(SceneRowBand {
                offset: -50,
                viewport_height: 600.0,
                ..band
            }),
            Some((0, 28))
        );
        assert_eq!(window(make_band(0.0, 0.0, 10)), None);
        assert_eq!(window(make_band(0.0, 20.0, 0)), None);
    }

    #[test]
    fn a_nested_band_uses_its_containers_content_origin_and_offset() {
        // 行带不是从容器视口顶端开始：视口顶端上方还有 1000 像素的头。
        let band = SceneRowBand {
            key: 2,
            container: None,
            top: 1000.0,
            local_top: 1000.0,
            row_height: 20.0,
            first_row: 10,
            total_rows: 100,
            viewport_height: 200.0,
            offset: 0,
        };
        assert_eq!(
            window(band),
            Some((0, 1)),
            "a band below the container viewport keeps a one-row anchor"
        );
        // 容器滚动到行带顶端：视口显示前 10 行。
        assert_eq!(
            window(SceneRowBand {
                offset: 1000,
                ..band
            }),
            Some((0, 10)),
            "the container viewport starts at the band"
        );
        // 容器滚动到行带内部 2100 像素处。
        assert_eq!(
            window(SceneRowBand {
                offset: 2100,
                ..band
            }),
            Some((55, 10))
        );
        // 同一行带的偏移是容器自己的偏移，不再是整页偏移。
        assert_eq!(band.top(), 1000.0);
        assert_eq!(band.viewport_height(), 200.0);
    }

    #[test]
    fn reveal_offsets_are_minimal_axis_moves() {
        // Above the viewport: align the (floored) top.
        assert_eq!(reveal_axis(100, 1000, 0.0, 700.0, -50.0, -30.0), 50);
        // Below: add the ceiling of the overflow.
        assert_eq!(reveal_axis(100, 1000, 0.0, 700.0, 690.0, 710.0), 110);
        // Fully visible: no movement.
        assert_eq!(reveal_axis(100, 1000, 0.0, 700.0, 10.0, 30.0), 100);
        // Taller than the viewport: the top edge wins.
        assert_eq!(reveal_axis(100, 1000, 0.0, 700.0, -50.0, 850.0), 50);
        // Clamped at both ends.
        assert_eq!(reveal_axis(10, 1000, 0.0, 700.0, -50.0, -30.0), 0);
        assert_eq!(reveal_axis(0, 1000, 0.0, 700.0, -50.0, -30.0), 0);
        assert_eq!(reveal_axis(1000, 1000, 0.0, 700.0, 690.0, 710.0), 1000);
        // Fractional geometry rounds away from the viewport edge.
        assert_eq!(reveal_axis(100, 1000, 0.0, 700.0, -49.5, -29.5), 50);
        assert_eq!(reveal_axis(100, 1000, 0.0, 700.0, 699.5, 700.5), 101);
        // The same rule applies to a horizontally scrolled container.
        assert_eq!(reveal_axis(0, 400, 20.0, 120.0, 20.0, 100.0), 0);
        assert_eq!(reveal_axis(0, 400, 20.0, 120.0, 200.0, 300.0), 180);
        assert_eq!(reveal_axis(200, 400, 20.0, 120.0, 0.0, 60.0), 180);
    }
}
