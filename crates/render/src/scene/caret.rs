//! 文本输入 caret 的视觉行导航。
//!
//! 宿主把方向键翻译成 [`CaretMotion`]，由场景按与绘制、命中、UIA 相同的
//! caret stops 计算目标字符偏移，再作为 keydown 提示交回 runtime。这里不
//! 依赖 runtime，也不复制文本布局：所有几何来自已提交场景。

use zenui_presentation::NodeId;
use zenui_style::Direction;

use crate::layout::geometry::Rect;

use super::{CaretStop, Scene};

/// 一次视觉行导航请求。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaretMotion {
    /// 上移一个视觉行，保持视觉 x。
    Up,
    /// 下移一个视觉行，保持视觉 x。
    Down,
    /// 上移一页（输入框可见高度的整行数）。
    PageUp,
    /// 下移一页。
    PageDown,
    /// 当前视觉行在方向上的起点。
    LineStart,
    /// 当前视觉行在方向上的终点。
    LineEnd,
}

/// 同一视觉行上的 caret stops；`y` 是行顶。
struct Line {
    y: f32,
    height: f32,
    stops: Vec<(usize, Rect)>,
}

impl Line {
    fn contains(&self, caret: Rect) -> bool {
        // caret 与行在同一内容坐标里；半像素容差覆盖 f32 舍入。
        (caret.y - self.y).abs() <= 0.5
    }

    /// 行内离 `x` 最近的 stop；同距时取较小的值偏移。
    fn nearest(&self, x: f32) -> Option<usize> {
        self.stops
            .iter()
            .min_by(|left, right| {
                let left_distance = (left.1.x - x).abs();
                let right_distance = (right.1.x - x).abs();
                left_distance
                    .total_cmp(&right_distance)
                    .then_with(|| left.0.cmp(&right.0))
            })
            .map(|(value, _)| *value)
    }

    /// 行内在方向上的首端或末端 stop。
    fn edge(&self, direction: Direction, start: bool) -> Option<usize> {
        let pick_start = (direction == Direction::Ltr) == start;
        self.stops
            .iter()
            .min_by(|left, right| {
                let order = if pick_start {
                    left.1.x.total_cmp(&right.1.x)
                } else {
                    right.1.x.total_cmp(&left.1.x)
                };
                order.then_with(|| left.0.cmp(&right.0))
            })
            .map(|(value, _)| *value)
    }
}

impl Scene {
    /// 文本输入从 `caret` 出发按视觉行移动的目标值偏移。
    ///
    /// 目标不存在（第一行上移、最后一行下移、空行端点已重合）时返回
    /// `None`。`caret` 与 caret stops 都是值字符偏移；密码掩码与占位符的
    /// 显示映射已由场景统一处理。
    pub fn caret_motion(&self, node: NodeId, caret: usize, motion: CaretMotion) -> Option<usize> {
        let element = self.node(node)?;
        let stops = element.caret_stops.as_ref()?;
        if stops.is_empty() {
            return None;
        }
        let current = element.caret_at_value(caret)?;
        let lines = visual_lines(stops);
        let index = lines.iter().position(|line| line.contains(current))?;
        match motion {
            CaretMotion::LineStart => lines[index].edge(self.direction(), true),
            CaretMotion::LineEnd => lines[index].edge(self.direction(), false),
            CaretMotion::Up => move_line(&lines, index, current.x, -1),
            CaretMotion::Down => move_line(&lines, index, current.x, 1),
            CaretMotion::PageUp | CaretMotion::PageDown => {
                let line_height = lines[index].height.max(1.0);
                let page = (element.rect().height / line_height).floor().max(1.0) as isize;
                let step = if motion == CaretMotion::PageUp {
                    -page
                } else {
                    page
                };
                let target = (index as isize + step)
                    .clamp(0, lines.len().saturating_sub(1) as isize)
                    as usize;
                if target == index {
                    return None;
                }
                lines[target].nearest(current.x)
            }
        }
    }
}

/// 按行顶把 caret stops 分组；stops 按值偏移递增，行按视觉顺序出现。
fn visual_lines(stops: &[CaretStop]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for stop in stops {
        match lines.last_mut() {
            Some(line) if line.contains(stop.caret) => {
                line.stops.push((stop.value_index, stop.caret));
            }
            _ => lines.push(Line {
                y: stop.caret.y,
                height: stop.caret.height,
                stops: vec![(stop.value_index, stop.caret)],
            }),
        }
    }
    lines
}

/// 相邻行移动；越界返回 `None`。
fn move_line(lines: &[Line], index: usize, x: f32, delta: isize) -> Option<usize> {
    let target = index as isize + delta;
    if target < 0 || target as usize >= lines.len() {
        return None;
    }
    lines[target as usize].nearest(x)
}
