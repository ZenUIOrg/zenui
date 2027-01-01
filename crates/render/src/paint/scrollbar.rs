//! 宿主/渲染器共用的覆盖式滚动条几何。
//!
//! 滚动条不是呈现快照元素，也没有 Node ID：它只由容器的 padding box、内容
//! 范围、已应用偏移与方向推导。GPU 绘制与宿主命中测试消费同一份几何
//! （ADR-0010 / ADR-0048）。窗口根与任意滚动容器共用这套几何；每个容器可在
//! 两个轴上各有一条。

use zenui_presentation::NodeId;
use zenui_style::Direction;

use crate::layout::geometry::{Point, Rect, Viewport};

use crate::scene::ScrollAxis;

/// 覆盖在容器 padding box 内侧的滚动条：固定厚度的轨道与按比例缩放的 thumb。
///
/// 垂直轨道在 LTR 下位于右缘、RTL 下位于左缘；水平轨道位于底缘，RTL 下
/// 偏移 0 对应右端（inline-start）。`clip` 是该容器实际生效的祖先裁剪，
/// 绘制与命中都先经过它。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrollbar {
    container: Option<NodeId>,
    axis: ScrollAxis,
    track: Rect,
    thumb: Rect,
    clip: Rect,
    colors: Option<([u8; 4], [u8; 4])>,
}

/// 轨道到容器 padding box 边缘的间距（逻辑像素）。
pub(crate) const INSET: f32 = 4.0;
/// 默认轨道厚度（逻辑像素）。
pub(crate) const THICKNESS: f32 = 8.0;
/// thumb 的最小长度（逻辑像素）。
const MIN_THUMB: f32 = 24.0;
/// 轨道与 thumb 的圆角半径（逻辑像素）。
#[cfg_attr(not(feature = "gpu"), allow(dead_code))]
pub(crate) const RADIUS: f32 = 4.0;

impl Scrollbar {
    /// 从场景的根滚动度量推导整页覆盖层；内容可以滚动且 thumb 短于轨道时才存在。
    ///
    /// 轨道位于视口行内末端（LTR 右缘、RTL 左缘）内侧并覆盖内容，不预留
    /// 布局空间。thumb 高度按 `viewport.height / content.height` 缩放，最小
    /// 24 逻辑像素；位置按已应用偏移在最大偏移中的比例落在剩余轨道上。
    /// 轨道短于最小 thumb、或 thumb 会填满轨道（没有拖动行程）的退化视口
    /// 没有滚动条。
    pub(crate) fn from_metrics(
        viewport: Viewport,
        content_extent: Rect,
        scroll_offset: i32,
        max_scroll_offset: i32,
        direction: Direction,
    ) -> Option<Self> {
        if max_scroll_offset <= 0 {
            return None;
        }
        let clip = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
        let padding_box = clip;
        let track_height = padding_box.height - INSET * 2.0;
        if track_height < MIN_THUMB || padding_box.width < INSET + THICKNESS {
            return None;
        }
        let thumb_height =
            (track_height * viewport.height() / content_extent.height).max(MIN_THUMB);
        if thumb_height >= track_height {
            return None;
        }
        Self::for_container(
            padding_box,
            None,
            ScrollAxis::Vertical,
            scroll_offset,
            max_scroll_offset,
            content_extent.height,
            direction,
            THICKNESS,
            false,
            clip,
        )
    }

    /// 为一个容器的一个轴构造覆盖层几何。
    ///
    /// 轨道在 padding box 内侧留 4 逻辑像素间距；轨道尺寸、thumb 尺寸与位置
    /// 按 `content_extent / viewport_extent` 与 `offset / max` 比例计算。
    /// `force` 为真（`overflow: scroll`）时内容未溢出也保留轨道；此时 thumb
    /// 填满轨道，没有拖动行程。厚度非正、轨道短于最小 thumb 或 thumb 会
    /// 填满轨道且非强制时返回 `None`。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn for_container(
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
    ) -> Option<Self> {
        if !thickness.is_finite() || thickness <= 0.0 || max < 0 {
            return None;
        }
        let (track_length, inset) = match axis {
            ScrollAxis::Vertical => (padding_box.height - INSET * 2.0, INSET),
            ScrollAxis::Horizontal => (padding_box.width - INSET * 2.0, INSET),
        };
        let cross_extent = match axis {
            ScrollAxis::Vertical => padding_box.width,
            ScrollAxis::Horizontal => padding_box.height,
        };
        if track_length < MIN_THUMB || cross_extent < INSET + thickness {
            return None;
        }
        let viewport_extent = match axis {
            ScrollAxis::Vertical => padding_box.height,
            ScrollAxis::Horizontal => padding_box.width,
        };
        if viewport_extent <= 0.0 || !content_extent.is_finite() || content_extent <= 0.0 {
            return None;
        }
        let fraction = if max > 0 {
            offset as f32 / max as f32
        } else {
            0.0
        };
        let thumb_length = (track_length * viewport_extent / content_extent).max(MIN_THUMB);
        let thumb_length = if force {
            thumb_length.min(track_length)
        } else if thumb_length >= track_length {
            return None;
        } else {
            thumb_length
        };
        let travel = track_length - thumb_length;
        let (track, thumb) = match axis {
            ScrollAxis::Vertical => {
                let track_x = if direction.is_rtl() {
                    padding_box.x + inset
                } else {
                    padding_box.right() - inset - thickness
                };
                let track = Rect::new(track_x, padding_box.y + inset, thickness, track_length);
                let y = track.y + travel * fraction.clamp(0.0, 1.0);
                (track, Rect::new(track.x, y, thickness, thumb_length))
            }
            ScrollAxis::Horizontal => {
                let track_y = padding_box.bottom() - inset - thickness;
                let track = Rect::new(padding_box.x + inset, track_y, track_length, thickness);
                // RTL 下偏移 0 对应 inline-start（右端），thumb 随偏移向左移动。
                let travelled = travel * fraction.clamp(0.0, 1.0);
                let x = if direction.is_rtl() {
                    track.right() - thumb_length - travelled
                } else {
                    track.x + travelled
                };
                (track, Rect::new(x, track.y, thumb_length, thickness))
            }
        };
        Some(Self {
            container,
            axis,
            track,
            thumb,
            clip,
            colors: None,
        })
    }

    /// 附加解析后的 `scrollbar-color` 自定义 `(thumb, track)` RGBA8 配色。
    pub(crate) const fn with_colors(mut self, colors: Option<([u8; 4], [u8; 4])>) -> Self {
        self.colors = colors;
        self
    }

    /// 声明的 `scrollbar-color` 自定义 `(thumb, track)` 配色；`None` 表示 `auto`（沿用调色板）。
    pub const fn colors(self) -> Option<([u8; 4], [u8; 4])> {
        self.colors
    }

    /// 这条滚动条所属的容器元素；窗口根为 `None`。
    pub const fn container(self) -> Option<NodeId> {
        self.container
    }

    /// 这条滚动条属于哪个轴。
    pub const fn axis(self) -> ScrollAxis {
        self.axis
    }

    /// 轨道矩形。
    pub const fn track(self) -> Rect {
        self.track
    }

    /// thumb 矩形；长度受最小长度约束，两端对应偏移的两端。
    pub const fn thumb(self) -> Rect {
        self.thumb
    }

    /// 该滚动条实际生效的祖先裁剪（场景坐标）。
    pub const fn clip(self) -> Rect {
        self.clip
    }

    /// 指针是否落在滚动条上。
    ///
    /// 宿主在普通元素命中之前调用，让覆盖层获得命中优先权；区分 thumb 与
    /// 轨道时再比较 [`Scrollbar::thumb`]。
    pub fn hit(self, point: Point) -> bool {
        self.clip.contains(point) && self.track.contains(point)
    }

    /// thumb 是否有拖动行程；内容未溢出时为 `false`。
    pub fn has_travel(self) -> bool {
        match self.axis {
            ScrollAxis::Vertical => self.thumb.height < self.track.height,
            ScrollAxis::Horizontal => self.thumb.width < self.track.width,
        }
    }
}
