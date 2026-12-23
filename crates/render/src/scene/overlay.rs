//! `overlay` intrinsic 的放置契约：解析意图、两阶段测量与 `ResolvedPlacement`。
//!
//! overlay 在逻辑树中保持声明位置，但不参与页面 Taffy 流：场景先完成页面
//! 布局，再独立测量 overlay 内容，解析锚点矩形，按请求的边尝试放置，必要时
//! 翻转到对侧、沿交叉轴 shift 并夹到 viewport 安全边距。空间不足时把主轴
//! 尺寸限制在该侧的可用空间内，超出部分由后续滚动容器接管。
//!
//! 放置结果同时供绘制、命中、damage 与辅助功能使用：场景元素矩形就是最终
//! 矩形，`Scene::placement` 给出解析后的边、对齐、锚点矩形、可用尺寸与
//! transform origin。
//!
//! `frame="window"` 是锚点放置之外的第二种框架：overlay 根铺满窗口客户区，
//! 子树按视口尺寸布局，服务需要背板铺满窗口的模态层（dialog、sheet）。它
//! 不接受锚点或 side 放置键；最终矩形是视口，动画原点是视口中心。

use zenui_presentation::{NodeId, SnapshotAttr, SnapshotElement, SnapshotNode};
use zenui_style::Direction;
use zenui_style::vocabulary::{CollisionPolicy, PlacementAlign, PlacementSide};

use crate::SceneError;
use crate::layout::geometry::{Point, Rect, Viewport};

/// overlay 与 viewport 边缘之间的安全边距（逻辑点）。
pub(super) const SAFE_MARGIN: f32 = 8.0;

/// overlay 的放置框架。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum OverlayFrame {
    /// 按锚点或虚拟点放置；无锚点时是安全边距内的静态浮层。
    Anchored,
    /// 铺满窗口客户区；不接受锚点与 side 放置键。
    Window,
}

/// 一个 overlay 元素的已解析放置意图。
pub(super) struct OverlaySpec {
    pub(super) node: NodeId,
    pub(super) side: PlacementSide,
    pub(super) align: PlacementAlign,
    pub(super) offset: f32,
    pub(super) align_offset: f32,
    pub(super) collision: CollisionPolicy,
    pub(super) collision_padding: f32,
    pub(super) arrow_padding: f32,
    pub(super) anchor: Option<NodeId>,
    pub(super) point: Option<Point>,
    pub(super) frame: OverlayFrame,
    /// 子树里有元素声明 `slide-from`；根进出场改用纯淡入淡出，平移交给
    /// 标记子树，避免整根缩放破坏边缘滑入。
    pub(super) slide: bool,
}

/// 供 L2 浮层目标布局缓存比对放置意图是否变化的轻量拷贝键（涵盖全部影响放置/尺寸上限的属性）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct OverlayPlacementKey {
    pub(super) side: PlacementSide,
    pub(super) align: PlacementAlign,
    pub(super) offset: f32,
    pub(super) align_offset: f32,
    pub(super) collision: CollisionPolicy,
    pub(super) collision_padding: f32,
    pub(super) arrow_padding: f32,
    pub(super) point: Option<Point>,
    pub(super) frame: OverlayFrame,
}

impl OverlaySpec {
    /// 提取影响放置几何与可用尺寸上限的缓存键。
    pub(super) const fn placement_key(&self) -> OverlayPlacementKey {
        OverlayPlacementKey {
            side: self.side,
            align: self.align,
            offset: self.offset,
            align_offset: self.align_offset,
            collision: self.collision,
            collision_padding: self.collision_padding,
            arrow_padding: self.arrow_padding,
            point: self.point,
            frame: self.frame,
        }
    }

    /// 只读取 `open`；层叠排序需要在解析全部放置意图之前跳过关闭的子树。
    pub(super) fn open_of(element: &SnapshotElement) -> Result<bool, SceneError> {
        match element.attr("open") {
            Some(attr) => attr.as_bool().ok_or_else(|| SceneError::InvalidPlacement {
                node: element.id(),
                reason: String::from("open must be a bool"),
            }),
            None => Ok(true),
        }
    }

    /// 解析一个 `overlay` 元素的数据属性与锚点关系。
    pub(super) fn from_element(element: &SnapshotElement) -> Result<Self, SceneError> {
        let node = element.id();
        Self::open_of(element)?;
        let side = match element.attr("side") {
            Some(attr) => {
                let text = attr
                    .as_text()
                    .ok_or_else(|| invalid(node, "side must be text"))?;
                PlacementSide::from_name(text).map_err(|_| {
                    invalid(
                        node,
                        "side must be top, bottom, left, right, start, end, inline-start or inline-end",
                    )
                })?
            }
            None => PlacementSide::Bottom,
        };
        let align = match element.attr("align") {
            Some(attr) => {
                let text = attr
                    .as_text()
                    .ok_or_else(|| invalid(node, "align must be text"))?;
                PlacementAlign::from_name(text)
                    .map_err(|_| invalid(node, "align must be start, center or end"))?
            }
            None => PlacementAlign::Start,
        };
        let offset = match element.attr("offset") {
            Some(attr) => parse_number(node, "offset", attr)?,
            None => 0.0,
        };
        let align_offset = match element.attr("align-offset") {
            Some(attr) => parse_number(node, "align-offset", attr)?,
            None => 0.0,
        };
        let collision = match element.attr("collision") {
            Some(attr) => {
                let text = attr
                    .as_text()
                    .ok_or_else(|| invalid(node, "collision must be text"))?;
                CollisionPolicy::from_name(text)
                    .map_err(|_| invalid(node, "collision must be flip, clamp or none"))?
            }
            None => CollisionPolicy::Flip,
        };
        let collision_padding = match element.attr("collision-padding") {
            Some(attr) => parse_non_negative_number(node, "collision-padding", attr)?,
            None => SAFE_MARGIN,
        };
        let arrow_padding = match element.attr("arrow-padding") {
            Some(attr) => parse_non_negative_number(node, "arrow-padding", attr)?,
            None => 0.0,
        };
        let anchor_x = number_attr(node, "anchor-x", element)?;
        let anchor_y = number_attr(node, "anchor-y", element)?;
        let point = match (anchor_x, anchor_y) {
            (None, None) => None,
            (Some(x), Some(y)) => Some(Point::new(x, y)),
            _ => {
                return Err(invalid(
                    node,
                    "anchor-x and anchor-y must be declared together",
                ));
            }
        };
        let anchor = element
            .semantics()
            .relations()
            .and_then(|relations| relations.anchor());
        if anchor.is_some() && point.is_some() {
            return Err(invalid(
                node,
                "an overlay cannot have both an anchor relation and anchor-x/anchor-y",
            ));
        }
        let frame = match element.attr("frame") {
            None => OverlayFrame::Anchored,
            Some(attr) => match attr.as_text() {
                Some("window") => OverlayFrame::Window,
                Some(_) => return Err(invalid(node, "frame must be window")),
                None => return Err(invalid(node, "frame must be text")),
            },
        };
        let slide = subtree_has_slide(element);
        if frame == OverlayFrame::Window {
            if anchor.is_some() || point.is_some() {
                return Err(invalid(
                    node,
                    "a window frame cannot have an anchor relation or anchor-x/anchor-y",
                ));
            }
            if [
                "side",
                "align",
                "offset",
                "align-offset",
                "collision",
                "collision-padding",
                "arrow-padding",
            ]
            .iter()
            .any(|key| element.attr(key).is_some())
            {
                return Err(invalid(
                    node,
                    "a window frame cannot declare side, align, offset, align-offset, collision, collision-padding or arrow-padding",
                ));
            }
        }
        Ok(Self {
            node,
            side,
            align,
            offset,
            align_offset,
            collision,
            collision_padding,
            arrow_padding,
            anchor,
            point,
            frame,
            slide,
        })
    }
}

fn invalid(node: NodeId, reason: &str) -> SceneError {
    SceneError::InvalidPlacement {
        node,
        reason: reason.to_owned(),
    }
}

/// 子树（含根）是否声明了 `slide-from`。
///
/// 只用它决定窗口框架的进出场是否退化为纯淡入淡出；滑动本身由标记元素
/// 按自己的最终矩形计算，根不需要知道具体边。
fn subtree_has_slide(element: &SnapshotElement) -> bool {
    if element.attr("slide-from").is_some() {
        return true;
    }
    element.children().any(|child| match child {
        SnapshotNode::Element(child) => subtree_has_slide(child),
        SnapshotNode::Text(_) => false,
    })
}

fn number_attr(
    node: NodeId,
    name: &'static str,
    element: &SnapshotElement,
) -> Result<Option<f32>, SceneError> {
    element
        .attr(name)
        .map(|attr| parse_number(node, name, attr))
        .transpose()
}

fn parse_number(node: NodeId, name: &'static str, attr: &SnapshotAttr) -> Result<f32, SceneError> {
    let text = attr
        .as_text()
        .ok_or_else(|| invalid(node, &format!("{name} must be a number")))?;
    match text.trim().parse::<f32>() {
        Ok(value) if value.is_finite() => Ok(value),
        _ => Err(invalid(node, &format!("{name} must be a finite number"))),
    }
}

fn parse_non_negative_number(
    node: NodeId,
    name: &'static str,
    attr: &SnapshotAttr,
) -> Result<f32, SceneError> {
    let value = parse_number(node, name, attr)?;
    if value < 0.0 {
        return Err(invalid(
            node,
            &format!("{name} must be a non-negative number"),
        ));
    }
    Ok(value)
}

/// 一次 overlay 放置的解析结果。
///
/// 场景元素矩形就是最终矩形；本类型补充放置意图的解析信息，供箭头、样式、
/// 进出场动画与行为层读取。`damage`、命中测试与辅助功能边界都使用同一份
/// 最终矩形，不读取放置意图重新计算。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedPlacement {
    side: PlacementSide,
    align: PlacementAlign,
    anchor_rect: Option<Rect>,
    available_width: f32,
    available_height: f32,
    transform_origin: Point,
    anchor_visible: bool,
    flipped: bool,
    clamped: bool,
    inside: bool,
    arrow_padding: f32,
}

impl ResolvedPlacement {
    /// 最终放置边；翻转后是实际使用的边。
    pub const fn side(self) -> PlacementSide {
        self.side
    }

    /// 请求的交叉轴对齐；shift 不会改变它。
    pub const fn align(self) -> PlacementAlign {
        self.align
    }

    /// 锚点在场景坐标中的矩形；虚拟锚点是零尺寸矩形，未锚定时为 `None`。
    pub const fn anchor_rect(self) -> Option<Rect> {
        self.anchor_rect
    }

    /// 解析边一侧可用的宽度（逻辑点）；竖直边是 viewport 扣除安全边距后的宽度。
    pub const fn available_width(self) -> f32 {
        self.available_width
    }

    /// 解析边一侧可用的高度（逻辑点）；水平边是 viewport 扣除安全边距后的高度。
    pub const fn available_height(self) -> f32 {
        self.available_height
    }

    /// 动画变换原点，位于 overlay 自身的局部坐标。
    ///
    /// 靠近锚点的边与对齐端点：`bottom` 是上缘、`top` 是下缘，`start`/`center`/
    /// `end` 选择对应的交叉轴位置。
    pub const fn transform_origin(self) -> Point {
        self.transform_origin
    }

    /// 锚点是否仍在 viewport 内；行为层据此关闭 overlay。
    ///
    /// 未锚定的 overlay（没有锚点关系与虚拟点）不跟随锚点，恒为 `true`。
    pub const fn anchor_visible(self) -> bool {
        self.anchor_visible
    }

    /// 是否因为空间不足翻转到对侧。
    pub const fn flipped(self) -> bool {
        self.flipped
    }

    /// 是否因碰撞处理限制或移动了最终矩形。
    pub const fn clamped(self) -> bool {
        self.clamped
    }

    /// 两侧都放不下且锚点本身不小于浮层时，是否回退放置在锚点内部。
    pub const fn inside(self) -> bool {
        self.inside
    }

    /// 箭头基部中心距浮层两端的安全留白（逻辑点）。
    pub const fn arrow_padding(self) -> f32 {
        self.arrow_padding
    }

    /// 窗口框架的放置结果：矩形是视口，没有锚点，动画原点是视口中心。
    pub(super) fn window_frame(viewport: Viewport) -> Self {
        Self {
            side: PlacementSide::Bottom,
            align: PlacementAlign::Start,
            anchor_rect: None,
            available_width: viewport.width(),
            available_height: viewport.height(),
            transform_origin: Point::new(viewport.width() / 2.0, viewport.height() / 2.0),
            anchor_visible: true,
            flipped: false,
            clamped: false,
            inside: false,
            arrow_padding: 0.0,
        }
    }

    /// 锁定边二次回填布局时保留首次碰撞解析记录的 `flipped` 标志。
    pub(super) const fn with_flipped(mut self, flipped: bool) -> Self {
        self.flipped = flipped;
        self
    }
}

/// 锚定 overlay 的箭头几何。
///
/// 箭头基部中心位于朝向锚点的 overlay 边缘：`Bottom`/`Top` 使用水平边，
/// `Right`/`Left` 使用竖直边。中心瞄准锚点矩形中心并夹在边缘内，因此
/// 翻转与交叉轴夹取之后箭头仍指向锚点。箭头只服务绘制：不参与布局、命中
/// 或辅助功能边界。
///
/// 由 [`Scene::overlay_arrow`](crate::Scene::overlay_arrow) 从已提交场景派生；
/// 组件不读取锚点几何，也不自行计算翻转。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementArrow {
    side: PlacementSide,
    center: Point,
}

impl PlacementArrow {
    pub(super) const fn new(side: PlacementSide, center: Point) -> Self {
        Self { side, center }
    }

    /// `ResolvedPlacement::side()` 的最终放置边；箭头位于它的对侧边缘。
    pub const fn side(self) -> PlacementSide {
        self.side
    }

    /// 箭头基部中心，场景坐标。
    pub const fn center(self) -> Point {
        self.center
    }
}

/// 箭头基部中心；箭头沿边缘瞄准锚点中心并夹在 `[start + padding + size/2,
/// end - padding - size/2]` 内。宽度不足以容纳箭头与留白时取边缘中点。
pub(super) fn arrow_center(
    side: PlacementSide,
    rect: Rect,
    anchor: Rect,
    size: f32,
    padding: f32,
) -> Option<Point> {
    if !size.is_finite() || size < 0.0 || !padding.is_finite() || padding < 0.0 {
        return None;
    }
    let inset = padding + size / 2.0;
    let point = match side {
        PlacementSide::Bottom => Point::new(
            clamp_along(anchor.x + anchor.width / 2.0, rect.x, rect.width, inset),
            rect.y,
        ),
        PlacementSide::Top => Point::new(
            clamp_along(anchor.x + anchor.width / 2.0, rect.x, rect.width, inset),
            rect.bottom(),
        ),
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => Point::new(
            rect.x,
            clamp_along(anchor.y + anchor.height / 2.0, rect.y, rect.height, inset),
        ),
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => Point::new(
            rect.right(),
            clamp_along(anchor.y + anchor.height / 2.0, rect.y, rect.height, inset),
        ),
    };
    Some(point)
}

fn clamp_along(desired: f32, start: f32, extent: f32, inset: f32) -> f32 {
    if extent <= inset * 2.0 {
        start + extent / 2.0
    } else {
        desired.clamp(start + inset, start + extent - inset)
    }
}

/// 一个已解析锚点：放置使用未裁剪矩形，可见性使用同一帧的有效裁剪。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AnchorGeometry {
    pub(super) rect: Rect,
    pub(super) visible: bool,
}

/// 已提交场景对一个元素锚点的可见性读数。
///
/// 只回答锚点是否仍在自己的有效裁剪内；paint transform、透明度、阴影、
/// 其它窗口遮挡与同窗口更高层覆盖都不参与。宿主用它构造锚点事实，并据此
/// 区分几何不可见、被关闭 overlay 子树隐藏与身份不存在。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorVisibility {
    /// 至少一部分锚点落在有效裁剪内。
    Visible,
    /// 锚点存在，但被 viewport 或祖先裁剪完全裁掉。
    Clipped,
    /// 锚点仍在已提交快照中，但位于关闭的 overlay 子树里；本帧未布局/绘制。
    Hidden,
    /// 场景里没有这个元素身份。
    Missing,
}

impl AnchorVisibility {
    /// 事实使用的布尔读数；`Visible` 为真，其余为假。
    pub const fn is_visible(self) -> bool {
        matches!(self, Self::Visible)
    }
}

/// 锚点在有效裁剪内是否可见。
///
/// 正尺寸轴要求正长度交集；零尺寸轴按点落在非空裁剪内判断。部分可见即为
/// 可见；裁剪为空时不可见。放置仍使用未裁剪锚点矩形，可见性只回答事实。
pub(super) fn anchor_visible(rect: Rect, clip: Rect) -> bool {
    if clip.width <= 0.0 || clip.height <= 0.0 {
        return false;
    }
    let x_visible = if rect.width > 0.0 {
        rect.x < clip.right() && rect.right() > clip.x
    } else {
        rect.x >= clip.x && rect.x <= clip.right()
    };
    let y_visible = if rect.height > 0.0 {
        rect.y < clip.bottom() && rect.bottom() > clip.y
    } else {
        rect.y >= clip.y && rect.y <= clip.bottom()
    };
    x_visible && y_visible
}

/// 两阶段放置：先测量 intrinsics 尺寸，再按逻辑边解析、翻转、锚点内回退、
/// 限制最大尺寸与有界交叉轴 shift 解析。
///
/// `measure` 以可选的最大宽高重新测量 overlay 内容；场景实现把限制写入
/// overlay 根的 Taffy `max_size` 并重排。返回最终矩形与解析结果。
pub(super) fn place(
    spec: &OverlaySpec,
    anchor: Option<AnchorGeometry>,
    viewport: Viewport,
    direction: Direction,
    mut measure: impl FnMut(Option<f32>, Option<f32>) -> Result<(f32, f32), SceneError>,
) -> Result<(Rect, ResolvedPlacement), SceneError> {
    let width = viewport.width();
    let height = viewport.height();
    let padding = spec.collision_padding;
    let max_width = (width - padding * 2.0).max(0.0);
    let max_height = (height - padding * 2.0).max(0.0);
    let ignore = spec.collision == CollisionPolicy::Ignore;
    let requested = spec.side.resolve(direction);
    let physical_align = physical_align(requested, spec.align, direction.is_rtl());

    let Some(anchor) = anchor else {
        // 没有锚点的 overlay 是静态浮层：落在碰撞留白内，不参与碰撞。
        let (content_width, content_height) = measure(Some(max_width), Some(max_height))?;
        let rect = Rect::new(padding, padding, content_width, content_height);
        return Ok((
            rect,
            ResolvedPlacement {
                side: requested,
                align: spec.align,
                anchor_rect: None,
                available_width: max_width,
                available_height: max_height,
                transform_origin: transform_origin_for(
                    requested,
                    spec.align,
                    direction,
                    content_width,
                    content_height,
                ),
                anchor_visible: true,
                flipped: false,
                clamped: false,
                inside: false,
                arrow_padding: spec.arrow_padding,
            },
        ));
    };

    let geometry = anchor;
    let anchor = geometry.rect;
    let anchor_visible = geometry.visible;
    let (mut content_width, mut content_height) = if ignore {
        measure(None, None)?
    } else {
        measure(Some(max_width), Some(max_height))?
    };
    let initial_width = content_width;
    let initial_height = content_height;

    let mut side = requested;
    let mut flipped = false;
    let mut clamped = false;
    let mut inside = false;

    if !ignore {
        let preferred_point = place_raw(
            anchor,
            content_width,
            content_height,
            side,
            physical_align,
            spec.offset,
            spec.align_offset,
        );
        let preferred_overflow = side_overflow(
            side,
            preferred_point,
            content_width,
            content_height,
            viewport,
            padding,
        );
        if spec.collision == CollisionPolicy::Flip && preferred_overflow > 0.0 {
            let opposite = side.opposite();
            let opposite_point = place_raw(
                anchor,
                content_width,
                content_height,
                opposite,
                physical_align,
                spec.offset,
                spec.align_offset,
            );
            let opposite_overflow = side_overflow(
                opposite,
                opposite_point,
                content_width,
                content_height,
                viewport,
                padding,
            );
            // 只在对侧溢出严格更小时翻转，防止对称不足空间下的抖动翻转。
            if opposite_overflow < preferred_overflow {
                side = opposite;
                flipped = true;
            }
        }

        let current_point = place_raw(
            anchor,
            content_width,
            content_height,
            side,
            physical_align,
            spec.offset,
            spec.align_offset,
        );
        let current_overflow = side_overflow(
            side,
            current_point,
            content_width,
            content_height,
            viewport,
            padding,
        );
        if current_overflow > 0.0 {
            // 仅在 `CollisionPolicy::Flip` 下允许落入锚点内部兜底；`Clamp` 保留
            // 请求边并在该侧剩余空间内压缩/夹取。
            let fits_inside = spec.collision == CollisionPolicy::Flip
                && if side.is_vertical() {
                    content_height > 0.0 && anchor.height >= content_height
                } else {
                    content_width > 0.0 && anchor.width >= content_width
                };
            if fits_inside {
                inside = true;
            } else {
                let available_main =
                    side_space(side, anchor, viewport, spec.offset, padding).max(0.0);
                if main_extent(side, content_width, content_height) > available_main {
                    let cap_width = if side.is_vertical() {
                        Some(max_width)
                    } else {
                        Some(available_main.min(max_width))
                    };
                    let cap_height = if side.is_vertical() {
                        Some(available_main.min(max_height))
                    } else {
                        Some(max_height)
                    };
                    let (measured_width, measured_height) = measure(cap_width, cap_height)?;
                    content_width = measured_width;
                    content_height = measured_height;
                    clamped = true;
                }
            }
        }
    }

    let raw = place_raw(
        anchor,
        content_width,
        content_height,
        side,
        physical_align,
        spec.offset,
        spec.align_offset,
    );
    let mut x = raw.x;
    let mut y = raw.y;

    if !ignore {
        let max_x = (width - padding - content_width).max(padding);
        let max_y = (height - padding - content_height).max(padding);
        if side.is_vertical() {
            if inside {
                let in_viewport = clamp_range(y, padding, height - content_height - padding);
                y = clamp_range(in_viewport, anchor.y, anchor.bottom() - content_height);
            } else {
                y = y.clamp(padding, max_y);
            }
            // 沿交叉轴 shift 保持在视口内，但不越过锚点远端；仅由 `align-offset` 导致、
            // 未触发视口 shift 的坐标保持原值。
            let shifted_x = clamp_range(x, padding, width - content_width - padding);
            x = if shifted_x == x {
                shifted_x
            } else {
                clamp_range(shifted_x, anchor.x - content_width, anchor.right())
            };
        } else {
            if inside {
                let in_viewport = clamp_range(x, padding, width - content_width - padding);
                x = clamp_range(in_viewport, anchor.x, anchor.right() - content_width);
            } else {
                x = x.clamp(padding, max_x);
            }
            let shifted_y = clamp_range(y, padding, height - content_height - padding);
            y = if shifted_y == y {
                shifted_y
            } else {
                clamp_range(shifted_y, anchor.y - content_height, anchor.bottom())
            };
        }
        clamped = clamped
            || inside
            || x != raw.x
            || y != raw.y
            || content_width != initial_width
            || content_height != initial_height;
    }

    let available_width = if side.is_vertical() || inside {
        max_width
    } else {
        side_space(side, anchor, viewport, spec.offset, padding).max(0.0)
    };
    let available_height = if !side.is_vertical() || inside {
        max_height
    } else {
        side_space(side, anchor, viewport, spec.offset, padding).max(0.0)
    };
    let placement = ResolvedPlacement {
        side,
        align: spec.align,
        anchor_rect: Some(anchor),
        available_width,
        available_height,
        transform_origin: transform_origin_for(
            side,
            spec.align,
            direction,
            content_width,
            content_height,
        ),
        anchor_visible,
        flipped,
        clamped,
        inside,
        arrow_padding: spec.arrow_padding,
    };
    Ok((Rect::new(x, y, content_width, content_height), placement))
}

fn clamp_range(value: f32, min: f32, max: f32) -> f32 {
    value.max(min).min(min.max(max))
}

fn physical_align(side: PlacementSide, align: PlacementAlign, rtl: bool) -> PlacementAlign {
    if rtl && side.is_vertical() {
        match align {
            PlacementAlign::Start => PlacementAlign::End,
            PlacementAlign::End => PlacementAlign::Start,
            PlacementAlign::Center => PlacementAlign::Center,
        }
    } else {
        align
    }
}

fn place_raw(
    anchor: Rect,
    content_width: f32,
    content_height: f32,
    side: PlacementSide,
    align: PlacementAlign,
    offset: f32,
    align_offset: f32,
) -> Point {
    let x = match side {
        PlacementSide::Bottom | PlacementSide::Top => {
            align_x(anchor, content_width, align, align_offset)
        }
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => {
            anchor.right() + offset
        }
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => {
            anchor.x - offset - content_width
        }
    };
    let y = match side {
        PlacementSide::Bottom => anchor.bottom() + offset,
        PlacementSide::Top => anchor.y - offset - content_height,
        PlacementSide::Right
        | PlacementSide::Left
        | PlacementSide::Start
        | PlacementSide::End
        | PlacementSide::InlineStart
        | PlacementSide::InlineEnd => align_y(anchor, content_height, align, align_offset),
    };
    Point::new(x, y)
}

fn side_overflow(
    side: PlacementSide,
    point: Point,
    width: f32,
    height: f32,
    viewport: Viewport,
    padding: f32,
) -> f32 {
    match side {
        PlacementSide::Bottom => point.y + height - (viewport.height() - padding),
        PlacementSide::Top => padding - point.y,
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => {
            point.x + width - (viewport.width() - padding)
        }
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => {
            padding - point.x
        }
    }
}

/// 解析边的可用主轴空间；不含碰撞留白时可能为负，调用方按需夹到 0。
fn side_space(
    side: PlacementSide,
    anchor: Rect,
    viewport: Viewport,
    offset: f32,
    padding: f32,
) -> f32 {
    match side {
        PlacementSide::Bottom => viewport.height() - padding - (anchor.bottom() + offset),
        PlacementSide::Top => anchor.y - offset - padding,
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => {
            viewport.width() - padding - (anchor.right() + offset)
        }
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => {
            anchor.x - offset - padding
        }
    }
}

fn main_extent(side: PlacementSide, width: f32, height: f32) -> f32 {
    if side.is_vertical() { height } else { width }
}

fn align_x(anchor: Rect, width: f32, align: PlacementAlign, align_offset: f32) -> f32 {
    match align {
        PlacementAlign::Start => anchor.x + align_offset,
        PlacementAlign::Center => anchor.x + anchor.width / 2.0 - width / 2.0 + align_offset,
        PlacementAlign::End => anchor.right() - width - align_offset,
    }
}

fn align_y(anchor: Rect, height: f32, align: PlacementAlign, align_offset: f32) -> f32 {
    match align {
        PlacementAlign::Start => anchor.y + align_offset,
        PlacementAlign::Center => anchor.y + anchor.height / 2.0 - height / 2.0 + align_offset,
        PlacementAlign::End => anchor.bottom() - height - align_offset,
    }
}

/// 按已解析放置边、逻辑对齐与排版方向计算 overlay 自身局部变换原点（供存活放置与退出幽灵共用）。
pub(super) fn transform_origin_for(
    side: PlacementSide,
    align: PlacementAlign,
    direction: Direction,
    width: f32,
    height: f32,
) -> Point {
    let resolved_side = side.resolve(direction);
    let phys_align = physical_align(resolved_side, align, direction.is_rtl());
    transform_origin(resolved_side, phys_align, width, height)
}

fn transform_origin(side: PlacementSide, align: PlacementAlign, width: f32, height: f32) -> Point {
    let (x, y) = match align {
        PlacementAlign::Start => (0.0, 0.0),
        PlacementAlign::Center => (width / 2.0, height / 2.0),
        PlacementAlign::End => (width, height),
    };
    match side {
        PlacementSide::Bottom => Point::new(x, 0.0),
        PlacementSide::Top => Point::new(x, height),
        PlacementSide::Right | PlacementSide::End | PlacementSide::InlineEnd => Point::new(0.0, y),
        PlacementSide::Left | PlacementSide::Start | PlacementSide::InlineStart => {
            Point::new(width, y)
        }
    }
}
