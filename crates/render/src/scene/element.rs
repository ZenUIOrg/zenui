//! 场景元素几何载荷、缓存键与命中路径类型。

use std::sync::{Arc, OnceLock};

use zenui_presentation::NodeId;
use zenui_style::Cursor;
use zenui_style::cascade::{ComputedStyle, PointerEventsVal, UserSelectVal};

use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect};

use super::intersect_rect;
use super::layout_overlay::OverlayGhostState;
use super::motion::PaintMatrix;
use super::overlay::ResolvedPlacement;
use super::paint_record::{TextRun, Visual};
use super::property_tree::{ClipId, EffectId};
use super::stacking::SceneLayer;
use super::style::ResolvedStyle;
#[allow(unused_imports)]
use super::{Scene, SceneRowBand};

/// 场景缓存键：快照 revision、宿主环境代际、交互路径代际与图标/图像注册表版本。
///
/// 五者独立：外观走快照 revision，系统偏好/DPI/滚动/焦点 modality 走环境代际，
/// hover/press/focus 路径走交互代际，自定义图标覆盖与图像登记表走各自单调递增版本号。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneKey {
    snapshot_revision: u64,
    env_generation: u64,
    interaction_generation: u64,
    icons_version: u64,
    images_version: u64,
}

impl SceneKey {
    /// 由构建本次场景的三个基础代际组成（图标/图像注册表版本默认 0，可经 [`Self::with_asset_versions`] 补充）。
    pub const fn new(
        snapshot_revision: u64,
        env_generation: u64,
        interaction_generation: u64,
    ) -> Self {
        Self {
            snapshot_revision,
            env_generation,
            interaction_generation,
            icons_version: 0,
            images_version: 0,
        }
    }

    /// 附加图标与图像注册表版本号。
    #[must_use]
    pub const fn with_asset_versions(mut self, icons_version: u64, images_version: u64) -> Self {
        self.icons_version = icons_version;
        self.images_version = images_version;
        self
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

    /// 构建本次场景时的 [`crate::IconRegistry`] 版本号。
    pub const fn icons_version(self) -> u64 {
        self.icons_version
    }

    /// 构建本次场景时的 [`crate::ImageRegistry`] 版本号。
    pub const fn images_version(self) -> u64 {
        self.images_version
    }
}

/// 一个已提交元素的绝对逻辑几何与内建视觉。
#[derive(Clone, Debug)]
pub struct SceneElement {
    pub(super) id: NodeId,
    pub(super) parent: Option<NodeId>,
    pub(super) tag: &'static str,
    pub(super) rect: Rect,
    /// 该元素实际生效的裁剪（场景坐标）：视口、祖先滚动容器 padding box 与
    /// intrinsic overlay 最终矩形的交集；自身 overflow 只裁剪其内容。
    pub(super) clip: Rect,
    /// 未平移的内容坐标边框盒；绘制记录与行带几何使用。
    pub(super) content_rect: Rect,
    /// CSS 内容盒（边框盒向内扣除已解析边框宽度与内边距后的场景坐标矩形），供 `ElementGeometry::content_rect` 与 `on:resize` 使用。
    pub(super) css_content_rect: Rect,
    pub(super) visual: Visual,
    pub(super) computed: Arc<ComputedStyle>,
    pub(super) resolved: ResolvedStyle,
    pub(super) layer: SceneLayer,
    pub(super) disabled: bool,
    pub(super) hovered: bool,
    pub(super) pointer_pressed: bool,
    pub(super) focused: bool,
    /// 已解析的光标：声明值、角色/固有默认、祖先继承与禁用覆盖的结果。
    pub(super) cursor: Cursor,
    /// 本地坐标下已整形的文本 run（零拷贝共享自 `PaintElement::text`）；场景坐标版本按需懒物化。
    pub(super) local_text: Arc<[TextRun]>,
    pub(super) text_origin: Point,
    pub(super) translated_text: OnceLock<Arc<[TextRun]>>,
    pub(super) caret_stops: Option<Arc<[CaretStop]>>,
    /// 视觉行内各可见字符簇的水平区间与值字符偏移（来自 Parley 视觉簇，供精确双击选词）。
    pub(super) char_spans: Option<Arc<[CharSpan]>>,
    /// 显示映射下的词区间（值字符偏移，半开、按逻辑顺序）。空白与硬换行
    /// 不属于任何词；截断后的隐藏后缀不产生词。非文本输入或空值时为 `None`。
    pub(super) word_ranges: Option<Arc<[(usize, usize)]>>,
    /// 逻辑段落区间（相邻硬换行之间，值字符偏移半开、不含硬换行字符，与整形保留的 `\n`/`\r\n`/`\r` 同源）。
    pub(super) paragraph_ranges: Option<Arc<[(usize, usize)]>>,
    /// 文本输入合法值字符长度（占位符或非文本输入为 0）；用于截断后缀与 CRLF 内部的边界校验。
    pub(super) caret_value_len: usize,
    /// 是否为多行 `<text-input>`（决定点击末行下方空白时是否直接落到文档末尾）。
    pub(super) multiline_input: bool,
    pub(super) placement: Option<ResolvedPlacement>,
    /// 存活 `<overlay>` 的框架、解析放置与最终测量上限快照，供退出幽灵复现与存活态完全一致的布局。
    pub(super) overlay_ghost_state: Option<OverlayGhostState>,
    /// 元素矩形不参与指针命中；子元素仍然正常命中。
    pub(super) hit_transparent: bool,
    pub(super) icon: Option<Arc<IconElement>>,
    pub(super) image: Option<Arc<ImageElement>>,
    /// 绘制变换、阴影与外轮廓之后的保守可视范围（场景坐标）。
    pub(super) paint_bounds: Rect,
    /// 属性树句柄与单源变换/裁剪派生几何（ADR-0077 / ADR-0079）。
    pub(super) clip_id: ClipId,
    /// 元素内容区裁剪句柄（在 `clip_id` 基础上追加元素自身 `overflow` 裁剪，供 caret 可见性与前景命中复用）。
    pub(super) content_clip_id: ClipId,
    pub(super) effect_id: EffectId,
    pub(super) world_transform: PaintMatrix,
    pub(super) inv_world_transform: Option<PaintMatrix>,
    pub(super) target_world_transform: PaintMatrix,
    /// 当前帧经变换后的边框盒场景 AABB（未裁剪）。
    pub(super) visual_bounds: Rect,
    /// 当前帧 `visual_bounds ∩ ancestor_overflow_clip`（不含 `clip-path`，保持 `sr-only` UIA 非空）。
    pub(super) uia_bounds: Rect,
    /// 目标帧经变换后的边框盒场景 AABB（供焦点显露与 overlay 锚点放置，无动效时等同 `visual_bounds`）。
    pub(super) target_visual_bounds: Rect,
    /// 目标帧本地边框盒尺寸 `(width, height)`（供焦点显露在布局展开动画期间按最终尺寸计算）。
    pub(super) target_local_size: (f32, f32),
    /// 稀疏 CSS 滚动扩展计算值（非默认时分配，供滚动吸附收集、显露边距与过滚阻断查询）。
    pub(super) scroll_style: Option<Box<super::scroll_snap::ScrollStyle>>,
}

/// 显示文本的一个字符边界；`value_index` 已换算回编辑器的字符偏移。
///
/// `caret` 是紧贴字体内容盒的光标矩形；`line_top..line_bottom` 是所在视觉行的完整行框
/// 纵向区间，供垂直优先命中测试无盲区定位目标行。
#[derive(Clone, Copy, Debug)]
pub(super) struct CaretStop {
    pub(super) value_index: usize,
    pub(super) caret: Rect,
    pub(super) line_top: f32,
    pub(super) line_bottom: f32,
}

/// 单个可见字符簇在元素本地坐标下的水平区间与值字符偏移（跳过硬换行与截断后缀）。
#[derive(Clone, Copy, Debug)]
pub(super) struct CharSpan {
    pub(super) line_top: f32,
    pub(super) line_bottom: f32,
    pub(super) x0: f32,
    pub(super) x1: f32,
    pub(super) value_index: usize,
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

    /// 绝对逻辑布局边框盒（含滚动偏移，未应用 CSS 变换与裁剪）。
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    pub(super) fn scroll_style(&self) -> super::scroll_snap::ScrollStyle {
        self.scroll_style.as_deref().copied().unwrap_or_default()
    }

    pub(super) const fn world_transform_matrix(&self) -> PaintMatrix {
        self.world_transform
    }

    pub(super) const fn target_world_transform_matrix(&self) -> PaintMatrix {
        self.target_world_transform
    }

    pub(super) const fn local_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.rect.width, self.rect.height)
    }

    /// 显式语义别名：绝对逻辑布局边框盒（等同 [`Self::rect`]，不含变换与裁剪）。
    pub const fn layout_rect(&self) -> Rect {
        self.rect
    }

    /// 元素本地坐标系下的边框盒尺寸 `(width, height)`。
    pub const fn local_size(&self) -> (f32, f32) {
        (self.rect.width, self.rect.height)
    }

    /// 目标帧本地坐标系下的边框盒矩形（供焦点显露按最终尺寸计算）。
    pub(super) const fn target_local_rect(&self) -> Rect {
        Rect::new(0.0, 0.0, self.target_local_size.0, self.target_local_size.1)
    }

    /// 当前帧经过变换后的边框盒场景 AABB（未裁剪）。
    pub const fn visual_bounds(&self) -> Rect {
        self.visual_bounds
    }

    /// 当前帧辅助功能（UIA）边界：`visual_bounds ∩ overflow_clip`（排除 `clip-path`，保证 `sr-only` 非空）。
    pub const fn uia_bounds(&self) -> Rect {
        self.uia_bounds
    }

    /// 目标帧经过变换后的边框盒场景 AABB（供焦点显露与 overlay 锚点放置，ADR-0079）。
    pub const fn target_visual_bounds(&self) -> Rect {
        self.target_visual_bounds
    }

    /// 元素本地坐标 → 场景坐标的完整 2D 仿射矩阵分量 `[a, b, c, d, tx, ty]`。
    pub const fn world_transform_components(&self) -> [f32; 6] {
        self.world_transform.components()
    }

    /// 场景坐标 → 元素本地坐标的逆 2D 仿射矩阵分量（奇异变换如 `scale(0)` 时返回 `None`）。
    pub fn inv_world_transform_components(&self) -> Option<[f32; 6]> {
        self.inv_world_transform.map(PaintMatrix::components)
    }

    /// 将场景坐标点逆映射到元素本地坐标系（边框盒左上角为 `(0, 0)`）；奇异变换返回 `None`。
    pub fn scene_to_local(&self, scene_point: Point) -> Option<Point> {
        let inv = self.inv_world_transform?;
        let p = inv.map_point(scene_point);
        (p.x.is_finite() && p.y.is_finite()).then_some(p)
    }

    /// 将元素本地坐标点映射到场景坐标系。
    pub fn local_to_scene(&self, local_point: Point) -> Point {
        self.world_transform.map_point(local_point)
    }

    /// CSS `pointer-events` 继承计算值。
    pub const fn pointer_events(&self) -> PointerEventsVal {
        self.resolved.pointer_events()
    }

    /// CSS `user-select` / `-webkit-user-select` 继承计算值。
    pub const fn user_select(&self) -> UserSelectVal {
        self.resolved.user_select()
    }

    /// 该元素在未变换布局空间下的传统轴对齐裁剪矩形（场景坐标）。
    ///
    /// 窗口根的裁剪是视口；嵌套滚动容器把它的 padding box 并入后代裁剪，
    /// intrinsic overlay 把最终矩形并入自己的子树。旋转/圆角 `overflow` 与 `clip-path` 的
    /// 精确命中由场景 `ClipTree` 承担，UIA 边界见 [`Self::uia_bounds`]。
    pub const fn clip(&self) -> Rect {
        self.clip
    }

    /// 未变换布局边框盒 [`Self::rect`] 与传统裁剪 [`Self::clip`] 相交后的矩形；完全被裁掉时面积为 0。
    ///
    /// 变换感知的可见边界与 UIA 边界请使用 [`Self::visual_bounds`] 与 [`Self::uia_bounds`]。
    pub fn clipped_rect(&self) -> Rect {
        intersect_rect(self.rect, self.clip)
    }

    /// 绘制变换、阴影与外轮廓之后的保守可视范围（场景坐标）。
    ///
    /// 覆盖旋转、缩放、平移与阴影/外轮廓越出边框盒的像素；布局几何仍由 [`Self::rect`] 提供，
    /// 命中、焦点显露、caret 与辅助功能边界遵循 ADR-0077 / ADR-0079 的变换感知几何。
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

    /// 场景坐标下的 CSS 内容盒（边框盒扣除已解析边框宽度与内边距，宽高钳位为非负）。
    pub const fn css_content_rect(&self) -> Rect {
        self.css_content_rect
    }

    /// 后端应绘制的内建视觉。
    pub const fn visual(&self) -> Visual {
        self.visual
    }

    /// 级联引擎产出的实时 [`ComputedStyle`]（含动效采样与自定义属性）。
    pub fn computed_style(&self) -> &ComputedStyle {
        &self.computed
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

    pub(super) const fn set_placement(&mut self, ghost_state: OverlayGhostState) {
        self.placement = Some(ghost_state.placement);
        self.overlay_ghost_state = Some(ghost_state);
    }

    /// 存活 `<overlay>` 根的放置框架、解析放置与最终测量上限快照；非 overlay 元素为 `None`。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) const fn overlay_ghost_state(&self) -> Option<OverlayGhostState> {
        self.overlay_ghost_state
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
    /// 元素完全在 viewport 外时为空；几何和样式仍可查询。场景坐标版本首次访问时按需懒物化。
    pub fn text(&self) -> &[TextRun] {
        if self.local_text.is_empty() || (self.text_origin.x == 0.0 && self.text_origin.y == 0.0) {
            return &self.local_text;
        }
        self.translated_text.get_or_init(|| {
            super::style_interp::translated_runs_arc(&self.local_text, self.text_origin)
        })
    }

    /// 图标叶节点的字形与放置；其他元素返回 `None`。
    ///
    /// `icon().rect()` 是去掉边框与内边距后的内容盒，坐标系与
    /// [`SceneElement::rect`] 相同（已按滚动偏移平移）。
    pub fn icon(&self) -> Option<&IconElement> {
        self.icon.as_deref()
    }

    /// 图像叶节点的内容盒、目标矩形与适配/对齐；其他元素返回 `None`。
    ///
    /// `image().content_rect()` 是去掉边框与内边距后的内容盒，绘制裁剪到它；
    /// `image().rect()` 是按 fit 缩放后的目标矩形，`cover` 与 `none` 时可能
    /// 超出内容盒。坐标系与 [`SceneElement::rect`] 相同（已按滚动偏移平移）。
    pub fn image(&self) -> Option<&ImageElement> {
        self.image.as_deref()
    }

    /// 文本输入内场景坐标 `point` 对应的字符边界；其他元素或奇异变换返回 `None`。
    ///
    /// 采用标准“先行后列”（垂直优先）命中规则，而非 2D 欧氏距离：
    /// - 落在某视觉行纵向范围内时，只在该行内寻找水平最近停靠位，绝不误跳到上方/下方更长行；
    /// - 多行输入点击末行下方空白时直接落到文档末尾；拖到元素顶边之上时落到文档开头；
    /// - 单行输入在上下内边距点击时仍按水平位置落到唯一行；
    /// - 组合中的 preedit 不属于 value，落在 preedit 内的点击夹到组合起点。
    pub fn caret_index(&self, point: Point) -> Option<usize> {
        let local_point = self.scene_to_local(point)?;
        let stops = self.caret_stops.as_ref()?;
        super::caret::hit_caret_stop(
            stops,
            self.char_spans.as_deref(),
            local_point,
            self.multiline_input,
        )
        .map(|hit| hit.caret_index)
    }

    /// 文本输入内场景坐标 `point` 实际覆盖的字符索引与边界命中结果（供精确双击选词复用）。
    pub(super) fn caret_hit(&self, point: Point) -> Option<super::caret::CaretHit> {
        let local_point = self.scene_to_local(point)?;
        let stops = self.caret_stops.as_ref()?;
        super::caret::hit_caret_stop(
            stops,
            self.char_spans.as_deref(),
            local_point,
            self.multiline_input,
        )
    }

    /// 值偏移处在元素本地坐标系下的 caret stop（供多行视觉行导航 [`Scene::caret_motion`] 与 [`Scene::line_range`] 使用）。
    ///
    /// 超过 `caret_value_len` 的越界偏移返回 `None`；落在被截断隐藏后缀或 CRLF 内部的合法偏移
    /// 回落到其前最近可见停靠位，保持程序查询、UIA 与视觉停靠的一致性。
    pub(super) fn local_caret_stop_at_value(&self, value_index: usize) -> Option<CaretStop> {
        if value_index > self.caret_value_len {
            return None;
        }
        let stops = self.caret_stops.as_ref()?;
        stops
            .iter()
            .filter(|stop| stop.value_index == value_index)
            .min_by(|left, right| left.caret.x.total_cmp(&right.caret.x))
            .copied()
            .or_else(|| {
                stops
                    .iter()
                    .filter(|stop| stop.value_index <= value_index)
                    .max_by(|left, right| {
                        left.value_index
                            .cmp(&right.value_index)
                            .then_with(|| right.caret.x.total_cmp(&left.caret.x))
                    })
                    .copied()
            })
    }

    /// 值偏移处在元素本地坐标系下的 caret 几何。
    pub(super) fn local_caret_at_value(&self, value_index: usize) -> Option<Rect> {
        self.local_caret_stop_at_value(value_index)
            .map(|stop| stop.caret)
    }

    /// 值偏移处经过变换后的场景坐标 caret 几何；IME 组合窗口用它对齐 preedit 起点。
    pub fn caret_at_value(&self, value_index: usize) -> Option<Rect> {
        let local = self.local_caret_at_value(value_index)?;
        Some(self.world_transform.map_rect(local))
    }
}

/// 一次命中的元素层级；路径按“最深命中 → 根”排列。
///
/// `rect` 是已平移到场景坐标的边框盒；`clip` 是这一级实际生效的裁剪
/// （视口、祖先滚动容器 padding box 与 intrinsic overlay 最终矩形的交集）；
/// `scroll_offset` 与 `scroll_x` 是这一级内容已经应用的垂直/水平滚动偏移。
/// 宿主把它换算成 `zenui_view::HitPath` 交给 runtime，场景本身不保留指针状态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitChainLevel {
    pub(super) node: NodeId,
    pub(super) rect: Rect,
    pub(super) clip: Option<Rect>,
    pub(super) scroll_offset: i32,
    pub(super) scroll_x: i32,
    pub(super) local_size: (f32, f32),
    pub(super) inv_world_transform: Option<[f32; 6]>,
}

impl HitChainLevel {
    /// 这一级的元素身份。
    pub const fn node(self) -> NodeId {
        self.node
    }

    /// 这一级的已提交窗口逻辑矩形（当前帧可视 AABB）。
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

    /// 这一级元素本地坐标系下的边框盒尺寸 `(width, height)`。
    pub const fn local_size(self) -> (f32, f32) {
        self.local_size
    }

    /// 场景坐标 → 本级本地坐标的逆 2D 仿射矩阵分量 `[a, b, c, d, tx, ty]`。
    pub const fn inv_world_transform(self) -> Option<[f32; 6]> {
        self.inv_world_transform
    }
}

/// 一次命中的完整路径；最深命中在前。
#[derive(Clone, Debug, PartialEq)]
pub struct HitChain {
    pub(super) levels: Vec<HitChainLevel>,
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
