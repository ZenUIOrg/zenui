//! 嵌套滚动容器：每容器偏移、裁剪几何、内容范围与滚动条计划。
//!
//! 偏移是宿主拥有的呈现环境输入，按 NodeId 随 `SceneEnv` 进入场景；场景在
//! 构建时把每个请求夹到 `[0, max]` 并通过 [`ScrollContainer`] 报告实际值。
//! 内容范围在发射前由一次纯布局测量得出：布局与滚动偏移无关，测量只读
//! Taffy 几何，不运行整形，也不改变 Node ID。
//!
//! 每个轴独立：`visible` 不裁剪也不滚动；`hidden` 裁剪但不可滚动；
//! `scroll` 与 `auto` 裁剪且可滚动。内层裁剪容器把它自己的溢出藏在外层
//! 内容范围之外，因此外层的滚动范围只包含未被内层裁掉的部分。
//!
//! 覆盖式滚动条不是场景元素：几何由容器 padding box、内容范围、已应用偏移
//! 与方向推导，不新增 Node ID；GPU 绘制与宿主命中读取同一份 [`Scrollbar`]。

use std::collections::HashMap;

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::Layout as TaffyLayout;
use zenui_presentation::NodeId;
use zenui_style::{Direction, Overflow};

use crate::layout::geometry::{Point, Rect, Viewport, intersects};
use crate::paint::Scrollbar;
use crate::text::TextShaper;

use super::Scene;
use super::element::SceneElement;
use super::motion::PaintMatrix;
use super::retained::RetainedLayout;
use super::scroll_snap::{
    ScrollStyle, resolve_scroll_padding_box, scroll_style_of, scrollbar_gutter_insets,
};
use super::stacking::SceneLayer;
use super::style::Intrinsic;

/// 覆盖式滚动条的默认厚度（逻辑像素）。
pub(super) const DEFAULT_SCROLLBAR_WIDTH: f32 = 8.0;

/// 一个容器的二维滚动偏移（逻辑像素）。
///
/// 正 `x` 把内容向负 x 方向移动，正 `y` 把内容向上移动。偏移是宿主呈现
/// 状态，不进入快照、不进入业务 Signal，也不改变 Node ID。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ScrollOffset {
    x: i32,
    y: i32,
}

impl ScrollOffset {
    /// 零偏移。
    pub const ZERO: Self = Self { x: 0, y: 0 };

    /// 由水平与垂直偏移构造。
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// 水平偏移。
    pub const fn x(self) -> i32 {
        self.x
    }

    /// 垂直偏移。
    pub const fn y(self) -> i32 {
        self.y
    }
}

/// 滚动条所在的轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollAxis {
    /// 垂直滚动条，覆盖在容器行内末端。
    Vertical,
    /// 水平滚动条，覆盖在容器底部。
    Horizontal,
}

impl ScrollAxis {
    /// 滚动条厚度的方向（轨道宽或高）。
    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Vertical)
    }
}

/// 一个滚动容器在本次场景中的几何与滚动度量。
///
/// `node` 为 `None` 表示窗口根；根的垂直滚动沿用整页模型，水平轴不滚动。
/// 所有矩形都是已平移的场景坐标；`padding_box` 是内容实际被裁剪到的矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollContainer {
    node: Option<NodeId>,
    border_box: Rect,
    padding_box: Rect,
    content_width: f32,
    content_height: f32,
    offset: ScrollOffset,
    max_offset: ScrollOffset,
    target_local_padding: Rect,
    target_max_offset: ScrollOffset,
    overflow_x: Overflow,
    overflow_y: Overflow,
    scrollbar_width: f32,
    layer: SceneLayer,
    scroll_style: ScrollStyle,
}

impl ScrollContainer {
    /// 容器元素身份；窗口根为 `None`。
    pub const fn node(self) -> Option<NodeId> {
        self.node
    }

    /// 容器边框盒（场景坐标）。
    pub const fn border_box(self) -> Rect {
        self.border_box
    }

    /// 内容被裁剪到的 padding box（场景坐标）。
    pub const fn padding_box(self) -> Rect {
        self.padding_box
    }

    /// 可滚动内容的宽度（逻辑点）；不小于 padding box 宽度。
    pub const fn content_width(self) -> f32 {
        self.content_width
    }

    /// 可滚动内容的高度（逻辑点）；不小于 padding box 高度。
    pub const fn content_height(self) -> f32 {
        self.content_height
    }

    /// 实际采用的偏移；请求值已夹到内容范围。
    pub const fn offset(self) -> ScrollOffset {
        self.offset
    }

    /// 每个轴的最大偏移。
    pub const fn max_offset(self) -> ScrollOffset {
        self.max_offset
    }

    /// 水平轴的溢出方式。
    pub const fn overflow_x(self) -> Overflow {
        self.overflow_x
    }

    /// 垂直轴的溢出方式。
    pub const fn overflow_y(self) -> Overflow {
        self.overflow_y
    }

    /// 该容器覆盖式滚动条的厚度 token 解析值；`0` 不绘制滚动条。
    pub const fn scrollbar_width(self) -> f32 {
        self.scrollbar_width
    }

    /// 滚动内边距 `scroll-padding-{top,right,bottom,left}` 计算值。
    pub const fn scroll_padding(
        self,
    ) -> zenui_style::cascade::BoxEdges<zenui_style::cascade::LengthPercentageOrAuto> {
        self.scroll_style.scroll_padding
    }

    /// 应用 `scroll-padding` 向内收缩后的最优可视区（snapport，场景坐标）。
    pub fn snapport(self) -> Rect {
        resolve_scroll_padding_box(self.padding_box, self.scroll_style.scroll_padding)
    }

    /// 滚动吸附类型 `scroll-snap-type`。
    pub const fn scroll_snap_type(self) -> zenui_style::cascade::ScrollSnapTypeVal {
        self.scroll_style.scroll_snap_type
    }

    /// 水平过滚行为 `overscroll-behavior-x`。
    pub const fn overscroll_x(self) -> zenui_style::cascade::OverscrollVal {
        self.scroll_style.overscroll_x
    }

    /// 垂直过滚行为 `overscroll-behavior-y`。
    pub const fn overscroll_y(self) -> zenui_style::cascade::OverscrollVal {
        self.scroll_style.overscroll_y
    }

    /// 滚动过渡行为 `scroll-behavior`。
    pub const fn scroll_behavior(self) -> zenui_style::cascade::ScrollBehaviorVal {
        self.scroll_style.scroll_behavior
    }

    /// 滚动条槽位预留 `scrollbar-gutter`。
    pub const fn scrollbar_gutter(self) -> zenui_style::cascade::ScrollbarGutterVal {
        self.scroll_style.scrollbar_gutter
    }

    /// 自定义滚动条配色 `scrollbar-color`（`(thumb, track)` RGBA8；`None` 表示 `auto`）。
    pub const fn scrollbar_color(self) -> Option<([u8; 4], [u8; 4])> {
        self.scroll_style.scrollbar_color
    }

    /// 容器在窗口中的层；overlay 层内的容器不把滚轮传给页面。
    pub const fn layer(self) -> SceneLayer {
        self.layer
    }

    /// 水平轴当前是否可以移动。
    pub const fn scrollable_x(self) -> bool {
        self.max_offset.x > 0
    }

    /// 垂直轴当前是否可以移动。
    pub const fn scrollable_y(self) -> bool {
        self.max_offset.y > 0
    }

    /// 水平轴是否接受用户滚动（与内容是否溢出无关）。
    pub const fn accepts_horizontal(self) -> bool {
        self.overflow_x.is_scrollable()
    }

    /// 垂直轴是否接受用户滚动（与内容是否溢出无关）。
    pub const fn accepts_vertical(self) -> bool {
        self.overflow_y.is_scrollable()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) const fn new(
        node: Option<NodeId>,
        border_box: Rect,
        padding_box: Rect,
        content_width: f32,
        content_height: f32,
        offset: ScrollOffset,
        max_offset: ScrollOffset,
        overflow_x: Overflow,
        overflow_y: Overflow,
        scrollbar_width: f32,
        layer: SceneLayer,
    ) -> Self {
        let local_padding = Rect::new(
            padding_box.x - border_box.x,
            padding_box.y - border_box.y,
            padding_box.width,
            padding_box.height,
        );
        Self {
            node,
            border_box,
            padding_box,
            content_width,
            content_height,
            offset,
            max_offset,
            target_local_padding: local_padding,
            target_max_offset: max_offset,
            overflow_x,
            overflow_y,
            scrollbar_width,
            layer,
            scroll_style: ScrollStyle::DEFAULT,
        }
    }

    /// 附加 CSS 滚动扩展计算值。
    pub(super) const fn with_scroll_style(mut self, scroll_style: ScrollStyle) -> Self {
        self.scroll_style = scroll_style;
        self
    }

    /// 附加 L2 目标布局期的本地内边距盒与最大滚动偏移（供元素焦点显露使用，不影响当前帧渲染与滚动条）。
    pub(super) const fn with_target_reveal(
        mut self,
        target_local_padding: Rect,
        target_max_offset: ScrollOffset,
    ) -> Self {
        self.target_local_padding = target_local_padding;
        self.target_max_offset = target_max_offset;
        self
    }

    /// 该轴的轨道页面尺寸：垂直用 padding box 高度，水平用宽度。
    pub const fn viewport_extent(self, axis: ScrollAxis) -> f32 {
        match axis {
            ScrollAxis::Vertical => self.padding_box.height,
            ScrollAxis::Horizontal => self.padding_box.width,
        }
    }

    /// 该轴的内容范围。
    pub const fn content_extent(self, axis: ScrollAxis) -> f32 {
        match axis {
            ScrollAxis::Vertical => self.content_height,
            ScrollAxis::Horizontal => self.content_width,
        }
    }

    /// 该轴的已应用偏移。
    pub const fn axis_offset(self, axis: ScrollAxis) -> i32 {
        match axis {
            ScrollAxis::Vertical => self.offset.y,
            ScrollAxis::Horizontal => self.offset.x,
        }
    }

    /// 该轴的最大偏移。
    pub const fn axis_max(self, axis: ScrollAxis) -> i32 {
        match axis {
            ScrollAxis::Vertical => self.max_offset.y,
            ScrollAxis::Horizontal => self.max_offset.x,
        }
    }

    /// 该轴是否可滚动且接受用户滚动。
    pub const fn axis_scrollable(self, axis: ScrollAxis) -> bool {
        match axis {
            ScrollAxis::Vertical => self.accepts_vertical(),
            ScrollAxis::Horizontal => self.accepts_horizontal(),
        }
    }

    /// 把该轴偏移夹到 `[0, max]`。
    pub fn clamp_axis(self, axis: ScrollAxis, offset: i32) -> i32 {
        offset.clamp(0, self.axis_max(axis))
    }

    /// 把二维偏移逐轴夹到 `[0, max]`。
    pub fn clamp(self, offset: ScrollOffset) -> ScrollOffset {
        ScrollOffset::new(
            self.clamp_axis(ScrollAxis::Horizontal, offset.x),
            self.clamp_axis(ScrollAxis::Vertical, offset.y),
        )
    }
}

/// 发射前的滚动计划：根与每个可滚动元素容器的内容范围与夹取后的偏移。
pub(super) struct ScrollPlan {
    pub(super) root_content_height: f32,
    pub(super) root_offset: i32,
    pub(super) root_max: i32,
    pub(super) root_target_max: i32,
    pub(super) containers: HashMap<TaffyNodeId, ContainerPlan>,
}

/// 一个元素容器的测量结果；几何仍是未平移的内容坐标。
pub(super) struct ContainerPlan {
    pub(super) overflow_x: Overflow,
    pub(super) overflow_y: Overflow,
    pub(super) scrollbar_width: f32,
    pub(super) content_width: f32,
    pub(super) content_height: f32,
    pub(super) offset: ScrollOffset,
    pub(super) max_offset: ScrollOffset,
    pub(super) target_local_padding: Rect,
    pub(super) target_max_offset: ScrollOffset,
    pub(super) scroll_style: ScrollStyle,
    pub(super) gutter_insets: (f32, f32),
}

impl ScrollPlan {
    /// 该 Taffy 节点的滚动计划；不在映射中表示它不是可滚动容器。
    pub(super) fn container(&self, node: TaffyNodeId) -> Option<&ContainerPlan> {
        self.containers.get(&node)
    }
}

/// 发射前测量全部滚动容器与根内容范围。
///
/// 布局与偏移无关：这里只读 Taffy 几何、元素解析样式和 `SceneEnv` 的请求
/// 偏移，不运行整形，也不修改保留布局。绝对定位节点按其包含块原点测量，
/// 与发射路径共用 `bases`。
pub(super) fn plan(
    layout: &RetainedLayout,
    viewport: Viewport,
    env: &super::SceneEnv,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    shaper: &mut TextShaper,
) -> ScrollPlan {
    let requested = env.scroll_offset_map();
    let mut origins = HashMap::new();
    assign_origins(
        layout,
        layout.root,
        Point::new(0.0, 0.0),
        bases,
        false,
        &mut origins,
    );
    let mut extents = HashMap::new();
    measure(
        layout,
        layout.root,
        Some(layout.root),
        bases,
        &origins,
        false,
        &mut extents,
    );
    let root_layout = layout
        .tree
        .layout(layout.root)
        .expect("a built layout has root geometry");
    // 窗口根高度由 Taffy 布局根高决定，使窗口化 `For` 的声明范围不随挂载行内部溢出抖动（ADR-0011）；
    // 仅并入经非裁剪祖先传播至根的正向变换视觉底边，使页面底部的变换元素可通过显露滚动触达。
    let transformed_bottom = extents
        .get(&layout.root)
        .map_or(f32::NEG_INFINITY, |ext| ext.transformed_bottom);
    let root_content_height = root_layout
        .size
        .height
        .max(transformed_bottom)
        .max(viewport.height());
    let root_max = (root_content_height - viewport.height()).max(0.0) as i32;
    let root_offset = env.scroll_offset().clamp(0, root_max);
    let mut containers = HashMap::new();
    collect_containers(
        layout,
        layout.root,
        Some(layout.root),
        bases,
        &origins,
        &extents,
        &requested,
        shaper,
        &mut containers,
    );
    // 存在活跃页面布局动画（L2 缓存含页面根）时，以目标布局几何与目标包含块映射补充各容器的目标显露上限，
    // 确保展开中的折叠/手风琴在首帧即可按最终位置计算焦点显露，不因当前帧高度未到位被截断为零。
    let root_target_max = if !layout.target_layout_rects.contains_key(&layout.root) {
        root_max
    } else {
        let t_bases = &layout.target_bases;
        let mut t_origins = HashMap::new();
        assign_origins(
            layout,
            layout.root,
            Point::new(0.0, 0.0),
            t_bases,
            true,
            &mut t_origins,
        );
        let mut t_extents = HashMap::new();
        measure(
            layout,
            layout.root,
            Some(layout.root),
            t_bases,
            &t_origins,
            true,
            &mut t_extents,
        );
        collect_target_reveal(
            layout,
            layout.root,
            Some(layout.root),
            t_bases,
            &t_origins,
            &t_extents,
            shaper,
            &mut containers,
        );
        let t_root_h = layout
            .target_layout_rects
            .get(&layout.root)
            .map_or(root_layout.size.height, |tb| tb.rect.height);
        let t_bottom = t_extents
            .get(&layout.root)
            .map_or(f32::NEG_INFINITY, |ext| ext.transformed_bottom);
        let t_content_h = t_root_h.max(t_bottom).max(viewport.height());
        (t_content_h - viewport.height()).max(0.0) as i32
    };
    ScrollPlan {
        root_content_height,
        root_offset,
        root_max,
        root_target_max,
        containers,
    }
}

/// 为一段独立放置的子树（intrinsic overlay）重算容器计划。
///
/// overlay 子树在页面布局之后按最终矩形重新测量，页面计划看不到它们；
/// 放置完成后用当前 Taffy 几何补算这一段的内容范围与夹取后的偏移。
pub(super) fn plan_subtree(
    layout: &RetainedLayout,
    root: TaffyNodeId,
    env: &super::SceneEnv,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    shaper: &mut TextShaper,
    containers: &mut HashMap<TaffyNodeId, ContainerPlan>,
) {
    let requested = env.scroll_offset_map();
    let icb_root = (!layout.tree.establishes_fixed_cb(root)).then_some(root);
    let mut origins = HashMap::new();
    assign_origins(layout, root, Point::ZERO, bases, false, &mut origins);
    let mut extents = HashMap::new();
    measure(layout, root, icb_root, bases, &origins, false, &mut extents);
    collect_containers(
        layout, root, icb_root, bases, &origins, &extents, &requested, shaper, containers,
    );
    if layout.target_layout_rects.contains_key(&root) {
        let t_bases = &layout.target_bases;
        let t_icb_root = (!layout.node_target_establishes_fixed_cb(root)).then_some(root);
        let mut t_origins = HashMap::new();
        assign_origins(layout, root, Point::ZERO, t_bases, true, &mut t_origins);
        let mut t_extents = HashMap::new();
        measure(
            layout,
            root,
            t_icb_root,
            t_bases,
            &t_origins,
            true,
            &mut t_extents,
        );
        collect_target_reveal(
            layout, root, t_icb_root, t_bases, &t_origins, &t_extents, shaper, containers,
        );
    }
}

/// 绝对定位节点 → 包含块；与发射共用同一张表。
pub(super) fn hoisted_bases(
    layout: &RetainedLayout,
) -> Result<HashMap<TaffyNodeId, TaffyNodeId>, super::SceneError> {
    let mut bases = HashMap::new();
    for node in layout
        .meta
        .keys()
        .copied()
        .chain(std::iter::once(layout.root))
    {
        for child in layout
            .tree
            .hoisted_children(node)
            .map_err(crate::layout::layout_error)?
        {
            bases.insert(*child, node);
        }
    }
    Ok(bases)
}

/// 读取节点的布局矩形（`use_target` 为真且存在 L2 目标缓存时优先读取目标布局）。
fn node_layout_rect(layout: &RetainedLayout, node: TaffyNodeId, use_target: bool) -> Rect {
    if use_target && let Some(&tb) = layout.target_layout_rects.get(&node) {
        return tb.rect;
    }
    layout
        .tree
        .layout(node)
        .map(|l| Rect::new(l.location.x, l.location.y, l.size.width, l.size.height))
        .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
}

fn is_hidden_for_scroll(layout: &RetainedLayout, node: TaffyNodeId, use_target: bool) -> bool {
    if use_target {
        layout.is_node_target_display_none(node)
    } else {
        layout.is_node_display_none(node)
    }
}

/// 每个节点的未平移边框盒原点；绝对定位节点取包含块原点。
fn assign_origins(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    origin: Point,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    use_target: bool,
    origins: &mut HashMap<TaffyNodeId, Point>,
) {
    if is_hidden_for_scroll(layout, node, use_target) {
        return;
    }
    origins.insert(node, origin);
    let Ok(children) = layout.tree.children(node) else {
        return;
    };
    for child in children {
        let rect = node_layout_rect(layout, child, use_target);
        let child_origin = match bases.get(&child) {
            Some(base) => {
                let base = origins.get(base).copied().unwrap_or(origin);
                Point::new(base.x + rect.x, base.y + rect.y)
            }
            None => Point::new(origin.x + rect.x, origin.y + rect.y),
        };
        assign_origins(layout, child, child_origin, bases, use_target, origins);
    }
}

/// 一个节点向外传播的内容范围（绝对布局坐标，含已声明 2D 变换后的正向视觉溢出包围盒）。
#[derive(Clone, Copy, Debug)]
struct Extent {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
    /// 子树内经声明 2D 变换产生且未被裁剪吸收的最大底边（无变换时为 `-inf`）。
    transformed_bottom: f32,
}

impl Extent {
    fn from_rect(r: Rect) -> Self {
        Self {
            left: r.x,
            top: r.y,
            right: r.right(),
            bottom: r.bottom(),
            transformed_bottom: f32::NEG_INFINITY,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
            transformed_bottom: self.transformed_bottom.max(other.transformed_bottom),
        }
    }
}

/// 解析节点的声明局部变换矩阵（`use_target == true` 时读取 L2 目标样式、目标几何与目标内边距）。
fn declared_local_transform(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    node_layout: &TaffyLayout,
    use_target: bool,
) -> Option<super::motion::PaintMatrix> {
    let meta = layout.meta.get(&node)?;
    let (resolved, cascade_transform, visuals, local_rect, border, padding) = if use_target {
        let resolved = meta.target_resolved.or(meta.resolved)?;
        if !resolved.has_declared_transform() {
            return None;
        }
        let tb = layout.target_layout_rects.get(&node).copied();
        let local_rect = tb.map_or_else(
            || Rect::new(0.0, 0.0, node_layout.size.width, node_layout.size.height),
            |b| Rect::new(0.0, 0.0, b.rect.width, b.rect.height),
        );
        (
            resolved,
            meta.target_cascade_transform.clone(),
            meta.target_paint_visuals.as_deref(),
            local_rect,
            tb.map_or(node_layout.border, |b| b.border),
            tb.map_or(node_layout.padding, |b| b.padding),
        )
    } else {
        let resolved = meta.resolved?;
        if !resolved.has_declared_transform() {
            return None;
        }
        (
            resolved,
            meta.cascade_transform.clone(),
            meta.paint_visuals.as_deref(),
            Rect::new(0.0, 0.0, node_layout.size.width, node_layout.size.height),
            node_layout.border,
            node_layout.padding,
        )
    };
    let ref_box = super::paint_visuals::transform_reference_box_with_insets(
        local_rect, border, padding, visuals,
    );
    let origin = super::paint_visuals::compute_transform_origin(ref_box, visuals);
    let mat = super::motion::SampledTransform::from_pair(resolved.transform(), cascade_transform)
        .to_matrix(ref_box, origin);
    (!mat.is_identity()).then_some(mat)
}

/// 节点是否为以视口根 `icb_root` 为包含块的 `position: fixed` 元素（不撑开任何容器滚动范围）。
///
/// 当独立子树根自身因声明变换建立了 `fixed` 包含块时，`icb_root` 为 `None`，托管在该根上的
/// `position: fixed` 子项归属该容器并正常参与其内容溢出统计。
fn is_viewport_fixed(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    icb_root: Option<TaffyNodeId>,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    use_target: bool,
) -> bool {
    is_position_fixed(layout, node, use_target)
        && bases.get(&node).is_none_or(|&base| icb_root == Some(base))
}

/// 自底向上测量每个节点可传播的内容范围。
///
/// 裁剪容器只把自己的边框盒传播给父级，内部溢出由它自己的滚动范围吸收；
/// 带声明 CSS 变换的节点将其本地边界盒与非裁剪后代一并映射到目标视觉空间，
/// 使正向视觉溢出撑开祖先滚动容器（负向溢出由容器 `max(0)` 自然忽略，绝不产生负滚动）。
fn measure(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    icb_root: Option<TaffyNodeId>,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    origins: &HashMap<TaffyNodeId, Point>,
    use_target: bool,
    extents: &mut HashMap<TaffyNodeId, Extent>,
) -> Extent {
    let origin = origins.get(&node).copied().unwrap_or(Point::ZERO);
    if is_hidden_for_scroll(layout, node, use_target) {
        return Extent {
            left: origin.x,
            top: origin.y,
            right: origin.x,
            bottom: origin.y,
            transformed_bottom: f32::NEG_INFINITY,
        };
    }
    let node_layout = layout
        .tree
        .layout(node)
        .expect("a measured node has layout");
    let rect = node_layout_rect(layout, node, use_target);
    let own_box = Rect::new(origin.x, origin.y, rect.width, rect.height);
    let own_extent = Extent::from_rect(own_box);
    let (overflow, contains_layout) =
        resolved_overflow_and_layout_contain(layout, node, use_target);
    let mut combined = own_extent;
    let children: Vec<TaffyNodeId> = layout
        .tree
        .children(node)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    for child in children {
        if is_hidden_for_scroll(layout, child, use_target) {
            continue;
        }
        let child_extent = measure(layout, child, icb_root, bases, origins, use_target, extents);
        // 脱离当前容器包含块的定位子项与视口固定定位元素不撑开本容器范围；
        // 以变换容器自身为包含块的 `position: fixed` 子项归属该容器并参与溢出统计。
        if bases.get(&child).is_some_and(|base| *base != node)
            || is_viewport_fixed(layout, child, icb_root, bases, use_target)
        {
            continue;
        }
        combined = combined.union(child_extent);
    }
    // 同时纳入以本节点为包含块的托管绝对定位或变换内 `position: fixed` 后代（排除视口固定节点），
    // 使非裁剪变换包裹层内正向溢出的托管后代能继续撑开外层滚动容器。
    let hoisted: &[TaffyNodeId] = if use_target {
        layout.target_hoisted.get(&node).map_or(&[], Vec::as_slice)
    } else {
        layout.tree.hoisted_children(node).unwrap_or(&[])
    };
    for &child in hoisted {
        if is_hidden_for_scroll(layout, child, use_target)
            || is_viewport_fixed(layout, child, icb_root, bases, use_target)
        {
            continue;
        }
        if let Some(&child_extent) = extents.get(&child) {
            combined = combined.union(child_extent);
        }
    }
    // `contain: layout` 按 CSS Containment 2 将后代溢出视为墨水溢出（绘制与命中仍不裁剪，但不撑开祖先滚动容器）。
    let clamp_x = overflow.0.clips() || contains_layout;
    let clamp_y = overflow.1.clips() || contains_layout;
    let pre_transform = Extent {
        left: if clamp_x {
            own_extent.left
        } else {
            combined.left
        },
        right: if clamp_x {
            own_extent.right
        } else {
            combined.right
        },
        top: if clamp_y {
            own_extent.top
        } else {
            combined.top
        },
        bottom: if clamp_y {
            own_extent.bottom
        } else {
            combined.bottom
        },
        transformed_bottom: if clamp_y {
            f32::NEG_INFINITY
        } else {
            combined.transformed_bottom
        },
    };
    let extent = if let Some(mat) = declared_local_transform(layout, node, node_layout, use_target)
    {
        let local = Rect::new(
            pre_transform.left - origin.x,
            pre_transform.top - origin.y,
            (pre_transform.right - pre_transform.left).max(0.0),
            (pre_transform.bottom - pre_transform.top).max(0.0),
        );
        let mapped = mat.map_rect(local);
        let mapped_rect = Rect::new(
            origin.x + mapped.x,
            origin.y + mapped.y,
            mapped.width,
            mapped.height,
        );
        Extent {
            transformed_bottom: mapped_rect.bottom(),
            ..Extent::from_rect(mapped_rect)
        }
    } else {
        pre_transform
    };
    extents.insert(node, extent);
    extent
}

/// 节点是否声明了 `position: fixed`（是否以视口为包含块由 `is_viewport_fixed` 结合 `bases` 与 `icb_root` 判定）。
fn is_position_fixed(layout: &RetainedLayout, node: TaffyNodeId, use_target: bool) -> bool {
    layout
        .meta
        .get(&node)
        .and_then(|meta| {
            if use_target {
                meta.target_style.as_ref().or(meta.style.as_ref())
            } else {
                meta.style.as_ref()
            }
        })
        .is_some_and(|s| s.position == taffy::prelude::Position::Fixed)
}

/// 节点的有效 `(overflow_x, overflow_y)` 及是否启用 `contain: layout` 滚动溢出隔离；非元素节点按 `visible` 处理。
fn resolved_overflow_and_layout_contain(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    use_target: bool,
) -> ((Overflow, Overflow), bool) {
    match layout.meta.get(&node) {
        Some(meta) => {
            let resolved = if use_target {
                meta.target_resolved.or(meta.resolved)
            } else {
                meta.resolved
            };
            resolved.map_or(
                ((Overflow::Visible, Overflow::Visible), false),
                |resolved| {
                    (
                        (
                            resolved.effective_overflow_x(),
                            resolved.effective_overflow_y(),
                        ),
                        resolved.contain().layout(),
                    )
                },
            )
        }
        None => ((Overflow::Visible, Overflow::Visible), false),
    }
}

/// 记录每个可滚动元素容器的内容范围与夹取后的偏移。
#[allow(clippy::too_many_arguments)]
fn collect_containers(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    icb_root: Option<TaffyNodeId>,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    origins: &HashMap<TaffyNodeId, Point>,
    extents: &HashMap<TaffyNodeId, Extent>,
    requested: &HashMap<NodeId, ScrollOffset>,
    shaper: &mut TextShaper,
    containers: &mut HashMap<TaffyNodeId, ContainerPlan>,
) {
    if layout.is_node_display_none(node) {
        return;
    }
    if let Some(meta) = layout.meta.get(&node)
        && let (Some(resolved), super::build::Kind::Element(id)) = (meta.resolved, meta.kind)
    {
        let (overflow_x, overflow_y) = (
            resolved.effective_overflow_x(),
            resolved.effective_overflow_y(),
        );
        if overflow_x.is_scrollable() || overflow_y.is_scrollable() {
            let origin = origins.get(&node).copied().unwrap_or(Point::ZERO);
            let node_layout = layout.tree.layout(node).expect("a planned node has layout");
            let border = node_layout.border;
            let border_box = Rect::new(
                origin.x,
                origin.y,
                node_layout.size.width,
                node_layout.size.height,
            );
            let scroll_style = scroll_style_of(meta.paint_visuals.as_deref());
            let (gl, gr) = scrollbar_gutter_insets(resolved, meta.paint_visuals.as_deref());
            let padding_box = Rect::new(
                border_box.x + border.left + gl,
                border_box.y + border.top,
                (border_box.width - border.left - border.right - gl - gr).max(0.0),
                (border_box.height - border.top - border.bottom).max(0.0),
            );
            let mut child_right = padding_box.right();
            let mut child_bottom = padding_box.bottom();
            let children: Vec<TaffyNodeId> = layout
                .tree
                .children(node)
                .map(|children| children.to_vec())
                .unwrap_or_default();
            for child in children {
                if bases.get(&child).is_some_and(|base| *base != node)
                    || is_viewport_fixed(layout, child, icb_root, bases, false)
                {
                    continue;
                }
                if let Some(extent) = extents.get(&child) {
                    child_right = child_right.max(extent.right);
                    child_bottom = child_bottom.max(extent.bottom);
                }
            }
            // 同时纳入以本容器为包含块的托管绝对定位或变换内 `position: fixed` 后代。
            if let Ok(hoisted) = layout.tree.hoisted_children(node) {
                for &child in hoisted {
                    if !is_viewport_fixed(layout, child, icb_root, bases, false)
                        && let Some(extent) = extents.get(&child)
                    {
                        child_right = child_right.max(extent.right);
                        child_bottom = child_bottom.max(extent.bottom);
                    }
                }
            }
            // 文本输入没有子节点：它自己整形的多行文本是滚动内容。用与
            // 发射相同的整形缓存测量自然尺寸，只读布局，不改变任何节点。
            if meta.intrinsic == Some(Intrinsic::TextInput)
                && let Some(context) = layout.tree.get_node_context(node)
            {
                let (content_origin, content_width) =
                    crate::layout::content_box(border_box, node_layout);
                let shaped = shaper.shape(&context.text, content_width, context.style);
                child_right = child_right.max(content_origin.x + shaped.layout().width());
                child_bottom = child_bottom.max(content_origin.y + shaped.layout().height());
            }
            let content_width = (child_right - padding_box.x).max(padding_box.width);
            let content_height = (child_bottom - padding_box.y).max(padding_box.height);
            let max_x = if overflow_x.is_scrollable() {
                (content_width - padding_box.width).max(0.0).floor() as i32
            } else {
                0
            };
            let max_y = if overflow_y.is_scrollable() {
                (content_height - padding_box.height).max(0.0).floor() as i32
            } else {
                0
            };
            let requested = requested.get(&id).copied().unwrap_or(ScrollOffset::ZERO);
            let local_padding = Rect::new(
                border.left + gl,
                border.top,
                padding_box.width,
                padding_box.height,
            );
            containers.insert(
                node,
                ContainerPlan {
                    overflow_x,
                    overflow_y,
                    scrollbar_width: resolved
                        .scrollbar_width()
                        .unwrap_or(DEFAULT_SCROLLBAR_WIDTH),
                    content_width,
                    content_height,
                    offset: ScrollOffset::new(
                        requested.x().clamp(0, max_x),
                        requested.y().clamp(0, max_y),
                    ),
                    max_offset: ScrollOffset::new(max_x, max_y),
                    target_local_padding: local_padding,
                    target_max_offset: ScrollOffset::new(max_x, max_y),
                    scroll_style,
                    gutter_insets: (gl, gr),
                },
            );
        }
    }
    let children: Vec<TaffyNodeId> = layout
        .tree
        .children(node)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    for child in children {
        collect_containers(
            layout, child, icb_root, bases, origins, extents, requested, shaper, containers,
        );
    }
}

/// 用 L2 目标布局几何补充各滚动容器的目标本地 padding box 与最大显露偏移。
#[allow(clippy::too_many_arguments)]
fn collect_target_reveal(
    layout: &RetainedLayout,
    node: TaffyNodeId,
    icb_root: Option<TaffyNodeId>,
    bases: &HashMap<TaffyNodeId, TaffyNodeId>,
    origins: &HashMap<TaffyNodeId, Point>,
    extents: &HashMap<TaffyNodeId, Extent>,
    shaper: &mut TextShaper,
    containers: &mut HashMap<TaffyNodeId, ContainerPlan>,
) {
    if layout.is_node_target_display_none(node) {
        return;
    }
    if let Some(plan) = containers.get_mut(&node)
        && let Some(meta) = layout.meta.get(&node)
    {
        let origin = origins.get(&node).copied().unwrap_or(Point::ZERO);
        let node_layout = layout.tree.layout(node).expect("a planned node has layout");
        let target_box = layout.target_layout_rects.get(&node).copied();
        let rect = target_box.map_or_else(
            || {
                Rect::new(
                    node_layout.location.x,
                    node_layout.location.y,
                    node_layout.size.width,
                    node_layout.size.height,
                )
            },
            |tb| tb.rect,
        );
        let border = target_box.map_or(node_layout.border, |tb| tb.border);
        let padding = target_box.map_or(node_layout.padding, |tb| tb.padding);
        let border_box = Rect::new(origin.x, origin.y, rect.width, rect.height);
        let (gl, gr) = meta
            .target_resolved
            .or(meta.resolved)
            .map_or((0.0, 0.0), |res| {
                scrollbar_gutter_insets(
                    res,
                    meta.target_paint_visuals
                        .as_deref()
                        .or(meta.paint_visuals.as_deref()),
                )
            });
        let padding_box = Rect::new(
            border_box.x + border.left + gl,
            border_box.y + border.top,
            (border_box.width - border.left - border.right - gl - gr).max(0.0),
            (border_box.height - border.top - border.bottom).max(0.0),
        );
        let mut child_right = padding_box.right();
        let mut child_bottom = padding_box.bottom();
        let children: Vec<TaffyNodeId> = layout
            .tree
            .children(node)
            .map(|children| children.to_vec())
            .unwrap_or_default();
        for child in children {
            if bases.get(&child).is_some_and(|base| *base != node)
                || is_viewport_fixed(layout, child, icb_root, bases, true)
            {
                continue;
            }
            if let Some(extent) = extents.get(&child) {
                child_right = child_right.max(extent.right);
                child_bottom = child_bottom.max(extent.bottom);
            }
        }
        if let Some(hoisted) = layout.target_hoisted.get(&node) {
            for &child in hoisted {
                if !is_viewport_fixed(layout, child, icb_root, bases, true)
                    && let Some(extent) = extents.get(&child)
                {
                    child_right = child_right.max(extent.right);
                    child_bottom = child_bottom.max(extent.bottom);
                }
            }
        }
        if meta.intrinsic == Some(Intrinsic::TextInput)
            && let Some(context) = meta
                .target_text
                .as_ref()
                .or_else(|| layout.tree.get_node_context(node))
        {
            let content_origin = Point::new(
                border_box.x + border.left + padding.left,
                border_box.y + border.top + padding.top,
            );
            let content_width =
                (border_box.width - border.left - border.right - padding.left - padding.right)
                    .max(0.0);
            let shaped = shaper.shape(&context.text, content_width, context.style);
            child_right = child_right.max(content_origin.x + shaped.layout().width());
            child_bottom = child_bottom.max(content_origin.y + shaped.layout().height());
        }
        let content_width = (child_right - padding_box.x).max(padding_box.width);
        let content_height = (child_bottom - padding_box.y).max(padding_box.height);
        let max_x = if plan.overflow_x.is_scrollable() {
            (content_width - padding_box.width).max(0.0).floor() as i32
        } else {
            0
        };
        let max_y = if plan.overflow_y.is_scrollable() {
            (content_height - padding_box.height).max(0.0).floor() as i32
        } else {
            0
        };
        plan.target_local_padding = Rect::new(
            border.left + gl,
            border.top,
            padding_box.width,
            padding_box.height,
        );
        plan.target_max_offset = ScrollOffset::new(max_x, max_y);
    }
    let children: Vec<TaffyNodeId> = layout
        .tree
        .children(node)
        .map(|children| children.to_vec())
        .unwrap_or_default();
    for child in children {
        collect_target_reveal(
            layout, child, icb_root, bases, origins, extents, shaper, containers,
        );
    }
}

/// 由滚动条参数构造覆盖层；内容不足或轨道退化时返回 `None`。
///
/// `force` 对应 `overflow: scroll`：内容未溢出时也保留轨道（thumb 填满，
/// 没有拖动行程）。`auto` 只在内容溢出且 thumb 短于轨道时出现。
#[allow(clippy::too_many_arguments)]
pub(super) fn scrollbar_for(
    padding_box: Rect,
    container: Option<NodeId>,
    axis: ScrollAxis,
    offset: i32,
    max: i32,
    content_extent: f32,
    direction: Direction,
    thickness: f32,
    force: bool,
    clip: Rect,
) -> Option<Scrollbar> {
    Scrollbar::for_container(
        padding_box,
        container,
        axis,
        offset,
        max,
        content_extent,
        direction,
        thickness,
        force,
        clip,
    )
}

/// 行带所属视口的已解析几何；坐标都是未平移的内容坐标。
pub(super) struct BandViewport {
    /// 最近的垂直裁剪祖先元素；`None` 是窗口根。
    pub(super) container: Option<NodeId>,
    /// 视口（padding box）顶端在内容坐标中的位置。
    pub(super) top: f32,
    /// 视口高度；窗口公式的可见高度。
    pub(super) height: f32,
    /// 该容器已应用的垂直偏移；窗口根是整页偏移。
    pub(super) offset: i32,
}

/// 从行带顶端 spacer 的实际布局祖先链解析视口。
///
/// 第一个在垂直轴上裁剪（`overflow` 非 `visible`）的祖先是视口；没有这样一个
/// 祖先时是窗口根。`hidden` 容器不消费用户滚动，偏移因此恒为零，但它的
/// padding box 仍是行带的可见范围。
pub(super) fn band_viewport(
    scene: &Scene,
    element_index: &HashMap<NodeId, usize>,
    spacer: &SceneElement,
) -> BandViewport {
    let mut parent = spacer.parent();
    while let Some(id) = parent {
        let Some(&index) = element_index.get(&id) else {
            break;
        };
        let element = &scene.elements[index];
        if element.resolved_style().effective_overflow_y().clips() {
            let content = element.content_rect();
            if let Some(container) = scene.scroll_container(Some(id)) {
                // padding box 在场景坐标中报告；减掉祖先平移得到内容坐标，
                // 与行带顶端统一坐标系。可滚动容器的 padding box 可能与边框盒不同。
                let translation = element.rect().y - content.y;
                let padding = container.padding_box();
                return BandViewport {
                    container: Some(id),
                    top: padding.y - translation,
                    height: padding.height,
                    offset: container.offset().y(),
                };
            }
            return BandViewport {
                container: Some(id),
                top: content.y,
                height: content.height,
                offset: 0,
            };
        }
        parent = element.parent();
    }
    BandViewport {
        container: None,
        top: 0.0,
        height: scene.viewport().height(),
        offset: scene.scroll_offset(),
    }
}

/// 记录一个元素容器的滚动度量与覆盖式滚动条。
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_scroll_container(
    viewport: Viewport,
    scene: &mut Scene,
    id: NodeId,
    rect: Rect,
    layout: &TaffyLayout,
    clip: Rect,
    plan: Option<&ContainerPlan>,
    direction: Direction,
    css_visible: bool,
    layer: SceneLayer,
) {
    let Some(plan) = plan else {
        return;
    };
    let (gl, gr) = plan.gutter_insets;
    let border_inner = Rect::new(
        rect.x + layout.border.left,
        rect.y + layout.border.top,
        (rect.width - layout.border.left - layout.border.right).max(0.0),
        (rect.height - layout.border.top - layout.border.bottom).max(0.0),
    );
    let padding_box = Rect::new(
        border_inner.x + gl,
        border_inner.y,
        (border_inner.width - gl - gr).max(0.0),
        border_inner.height,
    );
    let containers = std::sync::Arc::make_mut(&mut scene.scroll_containers);
    let idx = containers.len() as u32;
    containers.push(
        ScrollContainer::new(
            Some(id),
            rect,
            padding_box,
            plan.content_width,
            plan.content_height,
            plan.offset,
            plan.max_offset,
            plan.overflow_x,
            plan.overflow_y,
            plan.scrollbar_width,
            layer,
        )
        .with_target_reveal(plan.target_local_padding, plan.target_max_offset)
        .with_scroll_style(plan.scroll_style),
    );
    std::sync::Arc::make_mut(&mut scene.scroll_container_index).insert(id, idx);
    if !css_visible {
        return;
    }
    let viewport_rect = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    let x = clip.x.max(viewport_rect.x);
    let y = clip.y.max(viewport_rect.y);
    let bar_clip = Rect::new(
        x,
        y,
        (clip.right().min(viewport_rect.right()) - x).max(0.0),
        (clip.bottom().min(viewport_rect.bottom()) - y).max(0.0),
    );
    if !intersects(border_inner, bar_clip) {
        return;
    }
    let bar_colors = plan.scroll_style.scrollbar_color;
    if plan.overflow_y.is_scrollable()
        && let Some(bar) = scrollbar_for(
            border_inner,
            Some(id),
            ScrollAxis::Vertical,
            plan.offset.y(),
            plan.max_offset.y(),
            plan.content_height,
            direction,
            plan.scrollbar_width,
            plan.overflow_y == Overflow::Scroll,
            bar_clip,
        )
    {
        std::sync::Arc::make_mut(&mut scene.scrollbars).push(bar.with_colors(bar_colors));
    }
    if plan.overflow_x.is_scrollable()
        && let Some(bar) = scrollbar_for(
            padding_box,
            Some(id),
            ScrollAxis::Horizontal,
            plan.offset.x(),
            plan.max_offset.x(),
            plan.content_width,
            direction,
            plan.scrollbar_width,
            plan.overflow_x == Overflow::Scroll,
            bar_clip,
        )
    {
        std::sync::Arc::make_mut(&mut scene.scrollbars).push(bar.with_colors(bar_colors));
    }
}

/// 为滚动容器构造元素本地边框盒坐标系下的内联覆盖式滚动条（供 `DisplayList` 随容器变换与效果组绘制）。
pub(super) fn local_scrollbars_for(
    id: NodeId,
    local_rect: Rect,
    layout: &TaffyLayout,
    plan: Option<&ContainerPlan>,
    direction: Direction,
    css_visible: bool,
) -> Vec<Scrollbar> {
    let (Some(plan), true) = (plan, css_visible) else {
        return Vec::new();
    };
    let (gl, gr) = plan.gutter_insets;
    let local_inner = Rect::new(
        local_rect.x + layout.border.left,
        local_rect.y + layout.border.top,
        (local_rect.width - layout.border.left - layout.border.right).max(0.0),
        (local_rect.height - layout.border.top - layout.border.bottom).max(0.0),
    );
    let local_pad = Rect::new(
        local_inner.x + gl,
        local_inner.y,
        (local_inner.width - gl - gr).max(0.0),
        local_inner.height,
    );
    let bar_colors = plan.scroll_style.scrollbar_color;
    let mut out = Vec::new();
    if plan.overflow_y.is_scrollable()
        && let Some(bar) = scrollbar_for(
            local_inner,
            Some(id),
            ScrollAxis::Vertical,
            plan.offset.y(),
            plan.max_offset.y(),
            plan.content_height,
            direction,
            plan.scrollbar_width,
            plan.overflow_y == Overflow::Scroll,
            local_inner,
        )
    {
        out.push(bar.with_colors(bar_colors));
    }
    if plan.overflow_x.is_scrollable()
        && let Some(bar) = scrollbar_for(
            local_pad,
            Some(id),
            ScrollAxis::Horizontal,
            plan.offset.x(),
            plan.max_offset.x(),
            plan.content_width,
            direction,
            plan.scrollbar_width,
            plan.overflow_x == Overflow::Scroll,
            local_pad,
        )
    {
        out.push(bar.with_colors(bar_colors));
    }
    out
}

/// 在单个元素滚动容器的本地坐标系下计算显露偏移，并返回滚动后更新的目标场景变换矩阵。
///
/// 先经 `container_world^-1 * target_world` 将目标本地盒直接映入容器本地坐标（避免旋转容器
/// 产生二次 AABB 膨胀），再对照容器本地 padding box 逐轴求最小滚动增量，最后沿
/// `container_world` 线性部分把本地滚动位移 `(-dx, -dy)` 映回场景空间继续供外层求值。
pub(super) fn reveal_in_element_container(
    container: &ScrollContainer,
    container_world: PaintMatrix,
    target_local_rect: Rect,
    target_world: PaintMatrix,
    use_target: bool,
) -> (ScrollOffset, PaintMatrix) {
    let Some(inv) = container_world.inverse() else {
        return (container.offset(), target_world);
    };
    let rel = inv.then(target_world);
    let local_rect = rel.map_rect(target_local_rect);
    let local_pad = if use_target {
        container.target_local_padding
    } else {
        let border = container.border_box();
        let pad = container.padding_box();
        Rect::new(pad.x - border.x, pad.y - border.y, pad.width, pad.height)
    };
    let next_offset = reveal_offset_against_box(container, local_pad, local_rect, use_target);
    if next_offset == container.offset() {
        return (next_offset, target_world);
    }
    let dx = -(next_offset.x() - container.offset().x()) as f32;
    let dy = -(next_offset.y() - container.offset().y()) as f32;
    let [a, b, c, d, _, _] = container_world.components();
    let scene_dx = a * dx + c * dy;
    let scene_dy = b * dx + d * dy;
    let shifted_world = PaintMatrix::translate(scene_dx, scene_dy).then(target_world);
    (next_offset, shifted_world)
}

/// 对齐容器指定可视盒（元素容器为本地 padding box，窗口根为视口矩形）计算最小显露偏移。
pub(super) fn reveal_offset_against_box(
    container: &ScrollContainer,
    box_rect: Rect,
    rect: Rect,
    use_target: bool,
) -> ScrollOffset {
    let mut offset = container.offset();
    let max_offset = if use_target {
        container.target_max_offset
    } else {
        container.max_offset()
    };
    let snapport = resolve_scroll_padding_box(box_rect, container.scroll_padding());
    if container.accepts_vertical() {
        offset = ScrollOffset::new(
            offset.x(),
            reveal_axis(
                offset.y(),
                max_offset.y(),
                snapport.y,
                snapport.bottom(),
                rect.y,
                rect.bottom(),
            ),
        );
    }
    if container.accepts_horizontal() {
        offset = ScrollOffset::new(
            reveal_axis(
                offset.x(),
                max_offset.x(),
                snapport.x,
                snapport.right(),
                rect.x,
                rect.right(),
            ),
            offset.y(),
        );
    }
    offset
}

/// 吸收逆矩阵旋转/缩放投影在容器贴边处产生的 `f32` 舍入残差，保证重复显露幂等。
const REVEAL_EDGE_EPS: f32 = 1e-4;

/// 单轴显露：目标在起点之前时对齐顶端（顶部优先），越过终点时对齐末端，
/// 分数几何向视口外取整，结果夹到 `[0, max]`。
fn reveal_axis(offset: i32, max: i32, start: f32, end: f32, rect_start: f32, rect_end: f32) -> i32 {
    let delta = if rect_start + REVEAL_EDGE_EPS < start {
        rect_start.floor() as i32 - start.floor() as i32
    } else if rect_end - REVEAL_EDGE_EPS > end {
        (rect_end - end).ceil() as i32
    } else {
        0
    };
    offset.saturating_add(delta).clamp(0, max)
}

#[cfg(test)]
mod tests {
    use super::reveal_axis;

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
        // Sub-epsilon inverse-transform noise on exact edges stays idempotent.
        assert_eq!(reveal_axis(100, 1000, 0.0, 100.0, -1e-6, 100.00001), 100);
        assert_eq!(reveal_axis(100, 1000, 0.0, 100.0, -0.5, 100.0), 99);
    }
}
