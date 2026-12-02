//! 拖拽 auto-scroll：只消费适配器提供的已提交滚动几何。
//!
//! 行为不查询场景、不读滚动容器，也不写滚动偏移。适配器在拖拽期间把最近
//! 一个滚动容器的 padding box、当前偏移与最大偏移经
//! [`DragEvent::SetScrollViewport`](super::DragEvent::SetScrollViewport) 送进
//! 状态；每次指针采样后读取 [`DragState::auto_scroll`](super::DragState::auto_scroll)
//! 并把建议增量交给 runtime 的滚动能力。下一 turn 的已提交几何再回到行为，
//! 因此反馈环只经过提交后的场景，不读未提交的局部状态。

use zenui_view::Point;

/// 拖拽使用的轴。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DragAxis {
    /// 水平轴；坐标读取 `Point::x`。
    Horizontal,
    /// 垂直轴；坐标读取 `Point::y`。
    Vertical,
}

impl DragAxis {
    /// 取点在该轴上的逻辑坐标。
    const fn coordinate(self, point: Point) -> f32 {
        match self {
            Self::Horizontal => point.x(),
            Self::Vertical => point.y(),
        }
    }
}

/// 一个滚动容器的已提交几何（窗口逻辑像素）。
///
/// `start`/`end` 是容器 padding box 在轴上的两条物理边，必须满足
/// `start < end`；`offset` 是已应用的滚动偏移，`max_offset` 是内容允许的
/// 最大偏移。`start`/`end` 与滚动偏移无关，适配器直接取最近一次已提交
/// 场景的值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollViewport {
    axis: DragAxis,
    start: f32,
    end: f32,
    offset: f32,
    max_offset: f32,
}

impl ScrollViewport {
    /// 用轴、padding box 的两条边构造；初始偏移与最大偏移都是 0。
    pub const fn new(axis: DragAxis, start: f32, end: f32) -> Self {
        Self {
            axis,
            start,
            end,
            offset: 0.0,
            max_offset: 0.0,
        }
    }

    /// 设置当前已应用的滚动偏移。
    #[must_use]
    pub const fn with_offset(mut self, offset: f32) -> Self {
        self.offset = offset;
        self
    }

    /// 设置内容允许的最大滚动偏移。
    #[must_use]
    pub const fn with_max_offset(mut self, max_offset: f32) -> Self {
        self.max_offset = max_offset;
        self
    }

    /// 拖拽轴。
    pub const fn axis(self) -> DragAxis {
        self.axis
    }

    /// padding box 在轴上的起始边。
    pub const fn start(self) -> f32 {
        self.start
    }

    /// padding box 在轴上的结束边。
    pub const fn end(self) -> f32 {
        self.end
    }

    /// 当前已应用的滚动偏移。
    pub const fn offset(self) -> f32 {
        self.offset
    }

    /// 内容允许的最大滚动偏移。
    pub const fn max_offset(self) -> f32 {
        self.max_offset
    }
}

/// 一次自动滚动建议。
///
/// `delta` 是相对于当前偏移的增量，已夹到剩余可滚动范围内；适配器把它
/// 加到对应轴的偏移上并交给 runtime 的滚动能力。正增量把内容向负坐标
/// 方向移动，与 renderer 的 `ScrollOffset` 同一符号约定。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoScroll {
    axis: DragAxis,
    delta: f32,
}

impl AutoScroll {
    /// 滚动轴。
    pub const fn axis(self) -> DragAxis {
        self.axis
    }

    /// 建议的偏移增量（逻辑像素）。
    pub const fn delta(self) -> f32 {
        self.delta
    }
}

/// 根据指针位置与已提交几何计算建议增量。
///
/// 指针落在起始边或结束边的 `edge_zone` 内时按侵入比例给出增量；比例在
/// 到达边时饱和为 1，指针越过视口仍保持满速。边界的等号属于视口内侧：
/// 距离恰好等于 `edge_zone` 不滚动。偏移已到达对应端点时不产生建议。
pub(super) fn resolve(
    viewport: ScrollViewport,
    position: Point,
    edge_zone: f32,
    max_step: f32,
) -> Option<AutoScroll> {
    let span = viewport.end - viewport.start;
    if !span.is_finite() || span <= 0.0 {
        return None;
    }
    let offset = normalize_offset(viewport.offset);
    let max_offset = normalize_offset(viewport.max_offset);
    let edge_zone = normalize_distance(edge_zone).min(span / 2.0);
    let max_step = normalize_distance(max_step);
    if edge_zone <= 0.0 || max_step <= 0.0 {
        return None;
    }
    let coordinate = viewport.axis.coordinate(position);
    if !coordinate.is_finite() {
        return None;
    }
    let near = edge_ratio(coordinate - viewport.start, edge_zone);
    let far = edge_ratio(viewport.end - coordinate, edge_zone);
    if near <= 0.0 && far <= 0.0 {
        return None;
    }
    // 两侧同时进入边带只发生在很小的视口；取侵入更深的一侧，平手时优先
    // 起始边，让行为在对称输入下仍然确定。
    if near >= far {
        if offset <= 0.0 {
            return None;
        }
        let step = (near * max_step).min(offset);
        (step > 0.0).then_some(AutoScroll {
            axis: viewport.axis,
            delta: -step,
        })
    } else {
        if offset >= max_offset {
            return None;
        }
        let step = (far * max_step).min(max_offset - offset);
        (step > 0.0).then_some(AutoScroll {
            axis: viewport.axis,
            delta: step,
        })
    }
}

fn normalize_offset(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn normalize_distance(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// 侵入比例：距离达到边带外缘时为 0，到达或越过视口边时饱和为 1。
fn edge_ratio(distance: f32, edge_zone: f32) -> f32 {
    if !distance.is_finite() || distance >= edge_zone {
        return 0.0;
    }
    ((edge_zone - distance) / edge_zone).clamp(0.0, 1.0)
}
