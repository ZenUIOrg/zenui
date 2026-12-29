//! 文本输入 caret 的视觉行导航。
//!
//! 宿主把方向键翻译成 [`CaretMotion`]，由场景按与绘制、命中、UIA 相同的
//! caret stops 计算目标字符偏移，再作为 keydown 提示交回 runtime。这里不
//! 依赖 runtime，也不复制文本布局：所有几何来自已提交场景。

use zenui_presentation::NodeId;
use zenui_style::Direction;

use crate::layout::geometry::{Point, Rect};

use super::{CaretStop, CharSpan, Scene};

/// 垂直优先文本命中的完整结果：最近光标边界与指针物理覆盖的字符索引。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CaretHit {
    pub(super) caret_index: usize,
    /// 指针物理落点覆盖的字符偏移（用于精确双击选词：点击词末右半字符仍命中该词而非下一词）。
    pub(super) char_index: Option<usize>,
}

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

/// 同一视觉行上的 caret stops；同时记录字体内容顶边与完整行框纵向区间。
struct Line {
    caret_y: f32,
    top: f32,
    bottom: f32,
    height: f32,
    stops: Vec<(usize, Rect)>,
}

impl Line {
    fn contains_caret(&self, caret: Rect) -> bool {
        // caret 与行在同一内容坐标里；半像素容差覆盖 f32 舍入。
        (caret.y - self.caret_y).abs() <= 0.5
    }

    fn contains_stop(&self, stop: CaretStop) -> bool {
        (stop.line_top - self.top).abs() <= 0.5 && (stop.line_bottom - self.bottom).abs() <= 0.5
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

    /// 行内最小/最大值偏移（用于多行点击下方空白落文档末尾或上方拖出落文档开头）。
    fn min_value(&self) -> Option<usize> {
        self.stops.iter().map(|(v, _)| *v).min()
    }

    fn max_value(&self) -> Option<usize> {
        self.stops.iter().map(|(v, _)| *v).max()
    }

    /// 解析本行内物理坐标 `x` 覆盖的可见字符索引（直接复用 Parley 视觉簇包围盒，精确覆盖 LTR/RTL/BiDi/CRLF）。
    fn hit_char_at_x(&self, char_spans: Option<&[CharSpan]>, x: f32) -> Option<usize> {
        let spans = char_spans?;
        let mut leftmost: Option<(f32, usize)> = None;
        let mut rightmost: Option<(f32, usize)> = None;
        for span in spans {
            if (span.line_top - self.top).abs() > 0.5
                || (span.line_bottom - self.bottom).abs() > 0.5
            {
                continue;
            }
            if x >= span.x0 && x <= span.x1 {
                return Some(span.value_index);
            }
            if leftmost.is_none_or(|(lx, _)| span.x0 < lx) {
                leftmost = Some((span.x0, span.value_index));
            }
            if rightmost.is_none_or(|(rx, _)| span.x1 > rx) {
                rightmost = Some((span.x1, span.value_index));
            }
        }
        if let Some((lx, lchar)) = leftmost
            && x < lx
        {
            return Some(lchar);
        }
        rightmost.map(|(_, rchar)| rchar)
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

/// 严格“先行后列”垂直优先命中：绝不跨行按 2D 欧氏距离跳到上方或下方更长行。
pub(super) fn hit_caret_stop(
    stops: &[CaretStop],
    char_spans: Option<&[CharSpan]>,
    local_point: Point,
    multiline: bool,
) -> Option<CaretHit> {
    let lines = visual_lines(stops);
    let first = lines.first()?;
    let last = lines.last()?;

    // 1. 多行输入点击末行下方空白（含底部留白与下方拖选）：直接落到文档末尾，
    //    `char_index` 置 `None` 由 `word_range_at_point` 按同段逻辑末词解析（LTR/RTL 一致且不误选行尾空格）。
    if multiline && local_point.y >= last.bottom {
        let end = last.max_value()?;
        return Some(CaretHit {
            caret_index: end,
            char_index: None,
        });
    }
    // 2. 多行输入拖到边框顶边且高于首行顶边之上：落到文档开头（单行输入始终按水平 x 跟踪）。
    if multiline && local_point.y < 0.0 && local_point.y < first.top {
        let start = first.min_value()?;
        return Some(CaretHit {
            caret_index: start,
            char_index: None,
        });
    }
    // 3. 其余区域（首行上方内边距、任意行内、或单行输入的上下内边距/框外拖选）：
    //    先仅凭 `y` 选出唯一目标行，再在该行内部按 `x` 定位。
    let target_line = if local_point.y < first.top {
        first
    } else if local_point.y >= last.bottom {
        last
    } else {
        lines
            .iter()
            .find(|line| local_point.y >= line.top && local_point.y < line.bottom)
            .unwrap_or_else(|| {
                lines
                    .iter()
                    .min_by(|a, b| {
                        let da = vertical_distance(local_point.y, a.top, a.bottom);
                        let db = vertical_distance(local_point.y, b.top, b.bottom);
                        da.total_cmp(&db)
                    })
                    .unwrap_or(last)
            })
    };
    let caret_index = target_line.nearest(local_point.x)?;
    let char_index = target_line.hit_char_at_x(char_spans, local_point.x);
    Some(CaretHit {
        caret_index,
        char_index,
    })
}

fn vertical_distance(y: f32, top: f32, bottom: f32) -> f32 {
    if y < top {
        top - y
    } else if y > bottom {
        y - bottom
    } else {
        0.0
    }
}

impl Scene {
    /// 包含 `caret` 的词区间（值字符偏移，半开）。
    ///
    /// 词区间来自整形所用的分词语料：应用词典存在时按词典切分中文等复杂
    /// 脚本。caret 落在词首时选择该词；落在词间空白时选择下一个词；
    /// 落在文档末尾时选择最后一个词。空值、占位符或没有词时返回 `None`。
    pub fn word_range(&self, node: NodeId, caret: usize) -> Option<(usize, usize)> {
        let ranges = self.word_ranges(node)?;
        let length = ranges.last()?.1;
        let caret = caret.min(length);
        if let Some(range) = ranges
            .iter()
            .find(|(start, end)| *start <= caret && caret < *end)
        {
            return Some(*range);
        }
        if let Some(range) = ranges.iter().find(|(start, _)| *start >= caret) {
            return Some(*range);
        }
        ranges.last().copied()
    }

    /// 光标前一个词起点；已在文档开头且不在词内时返回 `None`。
    ///
    /// caret 位于词内（含词尾）时返回该词起点，位于词首或词间空白时返回
    /// 前一个词的起点。
    pub fn word_before(&self, node: NodeId, caret: usize) -> Option<usize> {
        let ranges = self.word_ranges(node)?;
        let length = ranges.last()?.1;
        let caret = caret.min(length);
        if let Some((start, _)) = ranges
            .iter()
            .find(|(start, end)| *start < caret && caret <= *end)
        {
            return Some(*start);
        }
        ranges
            .iter()
            .rev()
            .find(|(start, _)| *start < caret)
            .map(|(start, _)| *start)
    }

    /// 光标后一个词的终点；已在文档末尾时返回 `None`。
    ///
    /// caret 位于词内时返回该词终点；位于词尾或词间空白时返回下一个词的
    /// 终点，因此 Ctrl+Right 会跨过空白。
    pub fn word_after(&self, node: NodeId, caret: usize) -> Option<usize> {
        let ranges = self.word_ranges(node)?;
        let length = ranges.last()?.1;
        let caret = caret.min(length);
        if let Some((_, end)) = ranges
            .iter()
            .find(|(start, end)| *start <= caret && caret < *end)
        {
            return Some(*end);
        }
        ranges
            .iter()
            .find(|(start, _)| *start > caret)
            .map(|(_, end)| *end)
    }

    /// 场景坐标 `point` 对应的词或连续空白区间（值字符偏移，半开），供精准双击选词与词粒度拖选。
    ///
    /// 与 [`Self::word_range`] 按四舍五入后的光标边界查找不同，本入口直接使用垂直优先命中得到的
    /// 实际物理覆盖字符，消除“点击词尾右半字符误选下一个词”的偏移；当落点位于词间空白时返回
    /// 同段内的连续空白区间（对齐 Chrome / VS Code），空行/空段落直接返回 `None` 绝不跨 `\n` 误选邻行。
    pub fn word_range_at_point(&self, node: NodeId, point: Point) -> Option<(usize, usize)> {
        let element = self.node(node)?;
        let hit = element.caret_hit(point)?;
        let (para_start, para_end) = self.paragraph_range(node, hit.caret_index)?;
        if para_start >= para_end {
            return None;
        }
        let ranges = element.word_ranges.as_deref()?;
        if let Some(char_idx) = hit
            .char_index
            .filter(|&idx| idx >= para_start && idx < para_end)
        {
            if let Some(range) = ranges.iter().find(|(start, end)| {
                *start >= para_start && *end <= para_end && *start <= char_idx && char_idx < *end
            }) {
                return Some(*range);
            }
            // 落点位于词间空白（或行尾空格）时选中同段落内的连续空白段，严格受 `[para_start, para_end)` 约束。
            let gap_start = ranges
                .iter()
                .rev()
                .find(|(start, end)| *start >= para_start && *end <= char_idx)
                .map_or(para_start, |(_, end)| (*end).max(para_start));
            let gap_end = ranges
                .iter()
                .find(|(start, end)| *end <= para_end && *start > char_idx)
                .map_or(para_end, |(start, _)| (*start).min(para_end));
            if gap_start < gap_end {
                return Some((gap_start, gap_end));
            }
        }
        // 未覆盖具体可见字符时（如多行末行下方空白或顶边之上拖出），严格在当前段落内按逻辑边界选词。
        let caret = hit.caret_index.clamp(para_start, para_end);
        let para_words = || {
            ranges
                .iter()
                .copied()
                .filter(|(start, end)| *start >= para_start && *end <= para_end)
        };
        if let Some(range) = para_words().find(|(start, end)| *start <= caret && caret < *end) {
            return Some(range);
        }
        if let Some(range) = para_words().find(|(start, _)| *start >= caret) {
            return Some(range);
        }
        para_words().next_back().or(Some((para_start, para_end)))
    }

    /// 包含 `caret` 的逻辑段落区间（相邻硬换行 `\n` 之间，值字符偏移半开、不含 `\n`）。
    ///
    /// 软换行属于同一段落，三击选中整段（对齐 Chrome `<textarea>`）；空值或占位符返回 `None`。
    /// 对于 CRLF（`\r\n`）行尾之间的偏移，归属其前一段而非误跳末段。
    pub fn paragraph_range(&self, node: NodeId, caret: usize) -> Option<(usize, usize)> {
        let paragraphs = self.node(node)?.paragraph_ranges.as_deref()?;
        if paragraphs.is_empty() {
            return None;
        }
        let max_end = paragraphs.last()?.1;
        let caret = caret.min(max_end);
        paragraphs
            .iter()
            .rev()
            .find(|(start, _)| *start <= caret)
            .copied()
            .or_else(|| paragraphs.first().copied())
    }

    /// 场景坐标 `point` 所在的逻辑段落区间（值字符偏移，半开），供三击选段与段粒度拖选使用。
    pub fn paragraph_range_at_point(&self, node: NodeId, point: Point) -> Option<(usize, usize)> {
        let element = self.node(node)?;
        let caret = element.caret_index(point)?;
        self.paragraph_range(node, caret)
    }

    /// 包含 `caret` 的视觉行区间（值字符偏移，半开）。
    ///
    /// 行由与绘制、命中、UIA 相同的 caret stops 按行顶分组；软换行与硬
    /// 换行都产生新的视觉行。区间不含行尾的硬换行字符（它属于换行前的
    /// caret 位置，但三击选行只选择可见文本）。空值或占位符返回 `None`。
    pub fn line_range(&self, node: NodeId, caret: usize) -> Option<(usize, usize)> {
        let element = self.node(node)?;
        let stops = element.caret_stops.as_ref()?;
        if stops.is_empty() {
            return None;
        }
        let caret = caret.min(stops.iter().map(|stop| stop.value_index).max()?);
        let current = stops
            .iter()
            .filter(|stop| stop.value_index == caret)
            .min_by(|left, right| left.caret.x.total_cmp(&right.caret.x))
            .or_else(|| {
                stops.iter().min_by(|left, right| {
                    left.value_index
                        .abs_diff(caret)
                        .cmp(&right.value_index.abs_diff(caret))
                })
            })?;
        let y = current.caret.y;
        let (start, end) = stops
            .iter()
            .filter(|stop| (stop.caret.y - y).abs() <= 0.5)
            .fold((usize::MAX, 0usize), |(start, end), stop| {
                (start.min(stop.value_index), end.max(stop.value_index))
            });
        (start < end).then_some((start, end))
    }

    fn word_ranges(&self, node: NodeId) -> Option<&[(usize, usize)]> {
        self.node(node)?.word_ranges.as_deref()
    }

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
        let current = element.local_caret_at_value(caret)?;
        let lines = visual_lines(stops);
        let index = lines.iter().position(|line| line.contains_caret(current))?;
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

/// 按视觉行分组；stops 按值偏移递增，行按视觉顺序出现。
fn visual_lines(stops: &[CaretStop]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    for stop in stops {
        match lines.last_mut() {
            Some(line) if line.contains_stop(*stop) => {
                line.stops.push((stop.value_index, stop.caret));
            }
            _ => lines.push(Line {
                caret_y: stop.caret.y,
                top: stop.line_top,
                bottom: stop.line_bottom,
                height: (stop.line_bottom - stop.line_top).max(stop.caret.height),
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
