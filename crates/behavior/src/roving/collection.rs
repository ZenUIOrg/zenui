//! 集合键盘导航、焦点停靠与滚动辅助纯函数。
//!
//! 为 Tabs、RadioGroup、Toolbar、ToggleGroup、Grid/Calendar 与列表引擎提供
//! 无状态、不依赖 DOM/runtime 的共享计算：
//! - [`step_for`] 与 [`radio_step`]：按键与方向（含 RTL）到逻辑步进的映射；
//! - [`roving_stop`]：组内唯一 tab stop 的解析（记住项 -> 启用首选项 -> 首个启用项 -> 首个可聚焦项）；
//! - [`field_keeps_key`]：工具栏或复合容器内嵌文本字段何时保留光标键；
//! - [`move_index`] 与 [`move_grid`]：一维与二维网格的下标移动与循环；
//! - [`in_order`]：按文档/项顺序稳定归整值列表；
//! - [`scroll_to_show`]：带前后留白的单轴最小滚动目标。

use std::collections::HashMap;
use std::hash::Hash;

use zenui_view::Key;

use super::RovingAxis;

/// 集合内选择或高亮在屏幕上的移动方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionDirection {
    /// 未移动。
    None,
    /// 向物理左侧移动。
    Left,
    /// 向物理右侧移动。
    Right,
    /// 向物理上方移动。
    Up,
    /// 向物理下方移动。
    Down,
}

/// 集合导航按键映射出的逻辑步进。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionStep {
    /// 相对当前下标的逻辑偏移（正数向前，负数向后）。
    Delta(isize),
    /// 跳到逻辑第一项。
    First,
    /// 跳到逻辑最后一项。
    Last,
}

/// 单选组方向键步进：下与行内末端前进（`+1`），上与行内起点后退（`-1`）。
///
/// RTL 下左右互换，上下不变；其它键返回 `None`。
pub const fn radio_step(key: Key, rtl: bool) -> Option<isize> {
    match key {
        Key::ArrowDown => Some(1),
        Key::ArrowUp => Some(-1),
        Key::ArrowRight => Some(if rtl { -1 } else { 1 }),
        Key::ArrowLeft => Some(if rtl { 1 } else { -1 }),
        _ => None,
    }
}

/// 按主轴方向与书写方向把逻辑键映射为集合步进；非导航键返回 `None`。
pub const fn step_for(key: Key, axis: RovingAxis, rtl: bool) -> Option<CollectionStep> {
    match axis {
        RovingAxis::Both => match radio_step(key, rtl) {
            Some(delta) => Some(CollectionStep::Delta(delta)),
            None => match key {
                Key::Home => Some(CollectionStep::First),
                Key::End => Some(CollectionStep::Last),
                _ => None,
            },
        },
        RovingAxis::Vertical => match key {
            Key::ArrowDown => Some(CollectionStep::Delta(1)),
            Key::ArrowUp => Some(CollectionStep::Delta(-1)),
            Key::Home => Some(CollectionStep::First),
            Key::End => Some(CollectionStep::Last),
            _ => None,
        },
        RovingAxis::Horizontal => match key {
            Key::ArrowRight => Some(CollectionStep::Delta(if rtl { -1 } else { 1 })),
            Key::ArrowLeft => Some(CollectionStep::Delta(if rtl { 1 } else { -1 })),
            Key::Home => Some(CollectionStep::First),
            Key::End => Some(CollectionStep::Last),
            _ => None,
        },
    }
}

/// roving 候选成员的轻量描述，供 [`roving_stop`] 决定组内唯一 tab stop。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RovingCandidate {
    /// 成员稳定键。
    pub key: String,
    /// 成员是否禁用；启用成员优先获得 tab stop。
    pub disabled: bool,
    /// 成员是否允许获得焦点；`false` 的成员永远不会成为 tab stop。
    pub focusable: bool,
    /// 成员是否是首选停靠点（如已选中、已勾选或已按下）。
    pub preferred: bool,
}

impl RovingCandidate {
    /// 构造一个启用、可聚焦、非首选的候选成员。
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            disabled: false,
            focusable: true,
            preferred: false,
        }
    }

    /// 标记是否禁用。
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 标记是否可聚焦。
    #[must_use]
    pub const fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// 标记是否为首选停靠点。
    #[must_use]
    pub const fn preferred(mut self, preferred: bool) -> Self {
        self.preferred = preferred;
        self
    }
}

/// 解析组内唯一 tab stop：优先可聚焦的 `remembered`，其次首个启用的 `preferred`，
/// 再其次首个启用项，最后回退到首个可聚焦项。
pub fn roving_stop<'a>(items: &'a [RovingCandidate], remembered: Option<&str>) -> Option<&'a str> {
    roving_stop_iter(items.iter(), remembered)
}

/// 按引用迭代器解析组内唯一 tab stop，避免调用方为匹配切片签名而克隆候选列表。
pub(crate) fn roving_stop_iter<'a>(
    items: impl IntoIterator<Item = &'a RovingCandidate>,
    remembered: Option<&str>,
) -> Option<&'a str> {
    let mut first_focusable: Option<&'a str> = None;
    let mut first_enabled: Option<&'a str> = None;
    let mut first_preferred: Option<&'a str> = None;

    for item in items {
        if !item.focusable {
            continue;
        }
        if let Some(target) = remembered
            && item.key == target
        {
            return Some(item.key.as_str());
        }
        if first_focusable.is_none() {
            first_focusable = Some(item.key.as_str());
        }
        if !item.disabled {
            if first_enabled.is_none() {
                first_enabled = Some(item.key.as_str());
            }
            if first_preferred.is_none() && item.preferred {
                first_preferred = Some(item.key.as_str());
            }
        }
    }

    first_preferred.or(first_enabled).or(first_focusable)
}

/// 复合容器（如工具栏）中文本输入字段的光标快照，供 [`field_keeps_key`] 判断按键归属。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldCaret {
    /// 选区起点（无光标控件如复选框为 `None`）。
    pub start: Option<usize>,
    /// 选区终点（无光标控件为 `None`）。
    pub end: Option<usize>,
    /// 文本总长度（与 `start`/`end` 同一单位）。
    pub len: usize,
    /// 字段是否处于 RTL 书写方向。
    pub rtl: bool,
    /// 字段本身是否消费上下方向键（如多行输入或数字微调框）。
    pub uses_up_down: bool,
}

/// 判断聚焦中的字段是否应保留该键给自己，而不是让外层 roving 组移走焦点。
///
/// - `Home`/`End` 始终归字段；
/// - `ArrowUp`/`ArrowDown` 仅在 `field.uses_up_down` 时归字段；
/// - `ArrowLeft`/`ArrowRight` 在无光标控件中不保留，有非空选区时保留，光标未到达
///   按键指向的文本边界时保留，到达边界时释放给 roving 组。
pub const fn field_keeps_key(key: Key, field: FieldCaret) -> bool {
    match key {
        Key::Home | Key::End => true,
        Key::ArrowUp | Key::ArrowDown => field.uses_up_down,
        Key::ArrowLeft | Key::ArrowRight => {
            let (Some(start), Some(end)) = (field.start, field.end) else {
                return false;
            };
            if start != end {
                return true;
            }
            let backward = matches!(
                (key, field.rtl),
                (Key::ArrowLeft, false) | (Key::ArrowRight, true)
            );
            if backward { start > 0 } else { end < field.len }
        }
        _ => false,
    }
}

/// 计算一维集合中按步进移动后的目标下标；`count == 0` 返回 `None`。
pub fn move_index(
    index: usize,
    step: CollectionStep,
    count: usize,
    loop_wrap: bool,
) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match step {
        CollectionStep::First => Some(0),
        CollectionStep::Last => Some(count - 1),
        CollectionStep::Delta(delta) => {
            let count_i = i128::try_from(count).unwrap_or(i128::MAX);
            let index_i = i128::try_from(index).unwrap_or(i128::MAX);
            let next = index_i.saturating_add(delta as i128);
            if loop_wrap {
                Some(next.rem_euclid(count_i) as usize)
            } else {
                Some(next.clamp(0, count_i - 1) as usize)
            }
        }
    }
}

/// 二维网格（如日历、图标网格）的方向键移动；非网格导航键或空网格返回 `None`。
///
/// `columns` 必须大于 0；`ArrowLeft`/`ArrowRight` 在 RTL 下互换，`ArrowUp`/`ArrowDown`
/// 按行跨度 `columns` 移动，`Home`/`End` 跳到首尾。
pub fn move_grid(
    index: usize,
    key: Key,
    columns: usize,
    count: usize,
    rtl: bool,
    loop_wrap: bool,
) -> Option<usize> {
    if count == 0 || columns == 0 {
        return None;
    }
    let clamped = index.min(count - 1);
    match key {
        Key::ArrowRight => move_index(
            clamped,
            CollectionStep::Delta(if rtl { -1 } else { 1 }),
            count,
            loop_wrap,
        ),
        Key::ArrowLeft => move_index(
            clamped,
            CollectionStep::Delta(if rtl { 1 } else { -1 }),
            count,
            loop_wrap,
        ),
        Key::ArrowDown => {
            if let Some(next) = clamped.checked_add(columns)
                && next < count
            {
                return Some(next);
            }
            if loop_wrap {
                // 在同一列内回绕到首行，避免锯齿尾行跳入其它列。
                Some(clamped % columns)
            } else {
                Some(clamped)
            }
        }
        Key::ArrowUp => {
            if clamped >= columns {
                return Some(clamped - columns);
            }
            if loop_wrap {
                // 在同一列内回绕到包含该列的最后一行。
                let col = clamped % columns;
                let last_row = (count - 1 - col) / columns;
                Some(col + last_row * columns)
            } else {
                Some(clamped)
            }
        }
        Key::Home => move_index(clamped, CollectionStep::First, count, loop_wrap),
        Key::End => move_index(clamped, CollectionStep::Last, count, loop_wrap),
        _ => None,
    }
}

/// 按 `order` 中出现的位置稳定排序 `values`；`order` 含重复键时保留首次出现的位置，
/// 未出现在 `order` 中的值保持原有相对顺序排在末尾。
pub fn in_order<K: Clone + Eq + Hash>(values: &[K], order: &[K]) -> Vec<K> {
    let mut rank: HashMap<&K, usize> = HashMap::with_capacity(order.len());
    for (index, value) in order.iter().enumerate() {
        rank.entry(value).or_insert(index);
    }
    let mut sorted: Vec<(usize, usize, K)> = values
        .iter()
        .enumerate()
        .map(|(original_index, value)| {
            let key_rank = rank.get(value).copied().unwrap_or(usize::MAX);
            (key_rank, original_index, value.clone())
        })
        .collect();
    sorted.sort_by_key(|(key_rank, original_index, _)| (*key_rank, *original_index));
    sorted.into_iter().map(|(_, _, value)| value).collect()
}

/// 计算单轴上把区间 `[start, start + size]` 滚入视口所需的最小滚动偏移，并预留
/// `before`/`after` 边缘间距；已在可见范围内时保持原 `scroll`。
pub fn scroll_to_show(
    scroll: f32,
    viewport: f32,
    start: f32,
    size: f32,
    before: f32,
    after: f32,
) -> f32 {
    if start - before < scroll {
        (start - before).max(0.0)
    } else if start + size + after > scroll + viewport {
        (start + size + after - viewport).max(0.0)
    } else {
        scroll
    }
}
