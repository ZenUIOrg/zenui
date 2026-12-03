//! 数据网格的列模型：列校验、视觉顺序、固定分组、水平窗口与列宽夹取。
//!
//! 全部是纯函数与纯数据：排序手势、拖拽适配器与渲染只读取这里的结果，
//! 不另存第二份列顺序或窗口状态。列顺序按稳定列键保存，然后稳定分组为
//! 起始固定、未固定与结束固定三段；水平窗口只影响未固定段挂载哪些列。

use std::collections::{HashMap, HashSet};

use zenui_runtime::MountError;
use zenui_style::{Length, LengthUnit, TextAlign};

use crate::table::{TableColumn, TableColumnPin, TableColumnWidth};

/// 未固定列窗口在可见列之后额外挂载的缓冲列数。
pub(crate) const WINDOW_BUFFER: usize = 1;

/// 默认列宽下界（逻辑点）。
const DEFAULT_MIN_WIDTH: f32 = 32.0;
/// 默认列宽上界（逻辑点）。
const DEFAULT_MAX_WIDTH: f32 = 1440.0;

/// 校验并冻结的一列；渲染与适配器共享同一份。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ColumnSpec {
    pub(crate) key: String,
    pub(crate) label: String,
    /// 单元格在行数据里的声明下标；视觉重排不改变它。
    pub(crate) index: usize,
    /// 初始宽度（逻辑点）。
    pub(crate) width: f32,
    pub(crate) min_width: f32,
    pub(crate) max_width: f32,
    pub(crate) align: TextAlign,
    pub(crate) row_header: bool,
    pub(crate) sortable: bool,
    pub(crate) resizable: bool,
    pub(crate) editable: bool,
    pub(crate) pin: TableColumnPin,
}

impl ColumnSpec {
    /// 把宽度夹取到本列区间。
    pub(crate) fn clamp(&self, width: f32) -> f32 {
        width.clamp(self.min_width, self.max_width)
    }
}

fn width_points(width: Length, what: &'static str) -> Result<f32, MountError> {
    if width.unit() != LengthUnit::Points {
        return Err(MountError::Component(what));
    }
    let points = width.resolve(16.0);
    if !points.is_finite() || points <= 0.0 {
        return Err(MountError::Component(what));
    }
    Ok(points)
}

/// 校验列定义并冻结为列规格。
///
/// 数据网格要求每一列都有正的逻辑点固定宽度（`Length::px`）：列宽调整、
/// 固定分组与水平窗口都需要确定的像素几何；`Fill` 与 `em`/百分比宽度在
/// 挂载期拒绝。显式最小/最大宽度必须为正逻辑点且下界不大于上界；初始
/// 宽度被夹取到该区间。
pub(crate) fn build_columns(columns: Vec<TableColumn>) -> Result<Vec<ColumnSpec>, MountError> {
    if columns.is_empty() {
        return Err(MountError::Component(
            "a data grid needs at least one column",
        ));
    }
    let mut keys = HashSet::new();
    let mut specs = Vec::with_capacity(columns.len());
    for (index, column) in columns.into_iter().enumerate() {
        let key = column.key().trim().to_owned();
        let label = column.label().trim().to_owned();
        if key.is_empty() {
            return Err(MountError::Component(
                "a data grid column key must not be empty",
            ));
        }
        if label.is_empty() {
            return Err(MountError::Component(
                "a data grid column label must not be empty",
            ));
        }
        if !keys.insert(key.clone()) {
            return Err(MountError::Component(
                "data grid column keys must be unique",
            ));
        }
        let TableColumnWidth::Fixed(width) = column.column_width() else {
            return Err(MountError::Component(
                "a data grid column needs a fixed px width",
            ));
        };
        let width = width_points(width, "a data grid column width must be positive points")?;
        let min_width = match column.min_width_limit() {
            Some(min) => width_points(min, "a data grid column min width must be positive points")?,
            None => width.min(DEFAULT_MIN_WIDTH),
        };
        let max_width = match column.max_width_limit() {
            Some(max) => width_points(max, "a data grid column max width must be positive points")?,
            None => width.max(DEFAULT_MAX_WIDTH),
        };
        if min_width > max_width {
            return Err(MountError::Component(
                "a data grid column min width must not exceed its max width",
            ));
        }
        specs.push(ColumnSpec {
            key,
            label,
            index,
            width: width.clamp(min_width, max_width),
            min_width,
            max_width,
            align: column.alignment(),
            row_header: column.is_row_header(),
            sortable: column.is_sortable(),
            resizable: column.is_resizable(),
            editable: column.is_editable(),
            pin: column.pin_side(),
        });
    }
    Ok(specs)
}

/// 列键的固定侧；未知键按未固定处理（不会出现在规整后的顺序里）。
pub(crate) fn pin_of(specs: &[ColumnSpec], key: &str) -> TableColumnPin {
    specs
        .iter()
        .find(|spec| spec.key == key)
        .map_or(TableColumnPin::None, |spec| spec.pin)
}

/// 把原始列键序列规整为全部列的一个视觉排列。
///
/// 未知键忽略、重复键保留第一次出现、缺少的列按定义顺序补到末尾，最后
/// 按固定侧稳定分组：起始固定、未固定、结束固定。组内相对顺序保持输入。
pub(crate) fn normalize_order(specs: &[ColumnSpec], raw: &[String]) -> Vec<String> {
    let mut seen = HashSet::with_capacity(specs.len());
    let mut ordered = Vec::with_capacity(specs.len());
    for key in raw {
        if specs.iter().any(|spec| spec.key == *key) && seen.insert(key.clone()) {
            ordered.push(key.clone());
        }
    }
    for spec in specs {
        if seen.insert(spec.key.clone()) {
            ordered.push(spec.key.clone());
        }
    }
    let mut groups: [Vec<String>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for key in ordered {
        let slot = match pin_of(specs, &key) {
            TableColumnPin::Start => 0,
            TableColumnPin::None => 1,
            TableColumnPin::End => 2,
        };
        groups[slot].push(key);
    }
    groups.into_iter().flatten().collect()
}

/// 未固定列的视觉子序列。
pub(crate) fn middle_columns(order: &[String], specs: &[ColumnSpec]) -> Vec<String> {
    order
        .iter()
        .filter(|key| pin_of(specs, key) == TableColumnPin::None)
        .cloned()
        .collect()
}

/// 一个已解析的列窗口布局。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlotLayout {
    /// 视觉槽位内容；`None` 是窗口边界的空位。
    pub(crate) slots: Vec<Option<String>>,
    /// 列键到完整视觉顺序下标。
    visual: HashMap<String, usize>,
    /// 起始固定组的列数（槽位数相同）。
    pub(crate) start_count: usize,
    /// 未固定段的槽位数（含缓冲与空位）。
    pub(crate) middle_slots: usize,
    /// 未固定段在槽位列表里的起始下标。
    pub(crate) middle_start_slot: usize,
    /// 未固定段已挂载范围的起始逻辑下标。
    pub(crate) mounted_start: usize,
    /// 未固定段已挂载范围的结束逻辑下标（排他）。
    pub(crate) mounted_end: usize,
    /// 可见窗口起始逻辑下标。
    pub(crate) visible_start: usize,
    /// 可见窗口列数。
    pub(crate) visible_count: usize,
    /// 未固定列总数。
    pub(crate) middle_len: usize,
}

impl SlotLayout {
    /// 列键对应的槽位下标；列不在已挂载窗口时返回 `None`。
    pub(crate) fn slot_of(&self, key: &str) -> Option<usize> {
        let visual = self.visual_index(key)?;
        if visual < self.start_count {
            return Some(visual);
        }
        let middle_end = self.start_count + self.middle_len;
        if visual < middle_end {
            let middle_index = visual - self.start_count;
            if middle_index < self.mounted_start || middle_index >= self.mounted_end {
                return None;
            }
            return Some(self.middle_start_slot + (middle_index - self.mounted_start));
        }
        let end_index = visual - middle_end;
        Some(self.middle_start_slot + self.middle_slots + end_index)
    }

    /// 槽位当前代表的列键。
    pub(crate) fn column_at(&self, slot: usize) -> Option<&str> {
        self.slots.get(slot).and_then(Option::as_deref)
    }

    /// 列键的完整视觉下标。
    pub(crate) fn visual_index(&self, key: &str) -> Option<usize> {
        self.visual.get(key).copied()
    }

    /// 列键是否在未固定段。
    pub(crate) fn is_middle(&self, key: &str) -> bool {
        self.visual_index(key).is_some_and(|visual| {
            visual >= self.start_count && visual < self.start_count + self.middle_len
        })
    }

    /// 未固定列在未固定段中的下标。
    pub(crate) fn middle_index(&self, key: &str) -> Option<usize> {
        self.visual_index(key)
            .filter(|_| self.is_middle(key))
            .map(|visual| visual - self.start_count)
    }

    /// 把落在挂载窗口外的未固定列夹到最近的已挂载列。
    pub(crate) fn nearest_middle(&self, key: &str) -> Option<String> {
        if !self.is_middle(key) {
            return Some(key.to_owned());
        }
        let index = self.middle_index(key)?;
        let index = index.clamp(self.mounted_start, self.mounted_end.saturating_sub(1));
        self.slots
            .iter()
            .skip(self.middle_start_slot)
            .take(self.middle_slots)
            .flatten()
            .find(|column| self.middle_index(column) == Some(index))
            .cloned()
    }
}

/// 解析列窗口布局。
///
/// `first` 是可见窗口的起始未固定列下标，`window` 是可见列数；`None` 表示
/// 全部未固定列同时挂载。窗口两侧各多挂载一列缓冲，让一步键盘移动在窗口
/// 边界仍能落到已挂载的单元格上。
pub(crate) fn slot_layout(
    specs: &[ColumnSpec],
    order: &[String],
    first: usize,
    window: Option<usize>,
) -> SlotLayout {
    let middle = middle_columns(order, specs);
    let middle_len = middle.len();
    let starts: Vec<String> = order
        .iter()
        .filter(|key| pin_of(specs, key) == TableColumnPin::Start)
        .cloned()
        .collect();
    let ends: Vec<String> = order
        .iter()
        .filter(|key| pin_of(specs, key) == TableColumnPin::End)
        .cloned()
        .collect();
    let (visible_start, visible_count, mounted_start, mounted_end, middle_slots) = match window {
        Some(count) if middle_len > 0 => {
            let count = count.clamp(1, middle_len);
            let first = first.min(middle_len - count);
            // 可见窗口之后多挂载一列缓冲：向右的一步键盘移动总能落到已挂载
            // 槽位上；向左的边界移动会先推进窗口，再聚焦目标槽位（槽位元素
            // 稳定，提交后显示目标列）。
            let mounted_end = first
                .saturating_add(count)
                .saturating_add(WINDOW_BUFFER)
                .min(middle_len);
            (first, count, first, mounted_end, count + WINDOW_BUFFER)
        }
        _ => (0, middle_len, 0, middle_len, middle_len),
    };
    let start_count = starts.len();
    let mut slots: Vec<Option<String>> =
        Vec::with_capacity(start_count + middle_slots + ends.len());
    slots.extend(starts.into_iter().map(Some));
    for offset in 0..middle_slots {
        let index = mounted_start + offset;
        slots.push(middle.get(index).cloned().filter(|_| index < mounted_end));
    }
    slots.extend(ends.into_iter().map(Some));
    let visual: HashMap<String, usize> = order
        .iter()
        .enumerate()
        .map(|(index, key)| (key.clone(), index))
        .collect();
    SlotLayout {
        slots,
        visual,
        start_count,
        middle_slots,
        middle_start_slot: start_count,
        mounted_start,
        mounted_end,
        visible_start,
        visible_count,
        middle_len,
    }
}

/// 未固定列的可见窗口是否需要移动到包含 `index`。
pub(crate) fn reveal_middle(first: usize, count: usize, middle_len: usize, index: usize) -> usize {
    if middle_len == 0 {
        return 0;
    }
    let count = count.clamp(1, middle_len);
    let max_first = middle_len - count;
    let mut first = first.min(max_first);
    if index < first {
        first = index;
    } else if index >= first + count {
        first = index + 1 - count;
    }
    first.min(max_first)
}

/// 水平滚动一列；返回夹取后的窗口起点。
pub(crate) fn scroll_middle(first: usize, delta: isize, count: usize, middle_len: usize) -> usize {
    if middle_len == 0 {
        return 0;
    }
    let count = count.clamp(1, middle_len);
    let max_first = middle_len - count;
    (first as isize + delta).clamp(0, max_first as isize) as usize
}

/// 在完整视觉顺序里把一列移动到目标视觉下标（移除后插入语义）。
///
/// 目标被夹取到该列固定组的视觉范围内；跨固定组的移动被拒绝，结果仍按
/// 固定侧稳定分组。
pub(crate) fn move_column(
    order: &[String],
    specs: &[ColumnSpec],
    key: &str,
    target_visual: usize,
) -> Vec<String> {
    let pin = pin_of(specs, key);
    let group_indices: Vec<usize> = order
        .iter()
        .enumerate()
        .filter(|(_, candidate)| pin_of(specs, candidate) == pin)
        .map(|(index, _)| index)
        .collect();
    let (Some(&group_first), Some(&group_last)) = (group_indices.first(), group_indices.last())
    else {
        return order.to_vec();
    };
    let target = target_visual.clamp(group_first, group_last);
    let Some(origin) = order.iter().position(|candidate| candidate == key) else {
        return order.to_vec();
    };
    let mut next = order.to_vec();
    let item = next.remove(origin);
    next.insert(target.min(next.len()), item);
    normalize_order(specs, &next)
}

/// 键盘在固定组内移动一列（`delta` 为组内位置增量）。
pub(crate) fn shift_column(
    order: &[String],
    specs: &[ColumnSpec],
    key: &str,
    delta: isize,
) -> Vec<String> {
    let pin = pin_of(specs, key);
    let group: Vec<String> = order
        .iter()
        .filter(|candidate| pin_of(specs, candidate) == pin)
        .cloned()
        .collect();
    let Some(position) = group.iter().position(|candidate| candidate == key) else {
        return order.to_vec();
    };
    let target = (position as isize + delta).clamp(0, group.len() as isize - 1) as usize;
    if target == position {
        return order.to_vec();
    }
    let mut members = group;
    let item = members.remove(position);
    members.insert(target, item);
    let mut iter = members.into_iter();
    let next: Vec<String> = order
        .iter()
        .map(|candidate| {
            if pin_of(specs, candidate) == pin {
                iter.next()
                    .expect("every group member is replaced exactly once")
            } else {
                candidate.clone()
            }
        })
        .collect();
    normalize_order(specs, &next)
}

/// 把宽度向 `steps` 方向移动一档，并按列区间夹取。
pub(crate) fn step_width(spec: &ColumnSpec, current: f32, steps: i32, step: f32) -> f32 {
    spec.clamp(current + step * steps as f32)
}

/// 把逻辑点规整到 1/64 点；`Length` 自己完成定点量化。
pub(crate) fn quantize(points: f32) -> Length {
    Length::px(points)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(key: &str, width: f32, pin: TableColumnPin) -> ColumnSpec {
        ColumnSpec {
            key: key.to_owned(),
            label: key.to_owned(),
            index: 0,
            width,
            min_width: 32.0,
            max_width: 400.0,
            align: TextAlign::Start,
            row_header: false,
            sortable: true,
            resizable: true,
            editable: false,
            pin,
        }
    }

    fn specs() -> Vec<ColumnSpec> {
        vec![
            column("a", 100.0, TableColumnPin::Start),
            column("b", 100.0, TableColumnPin::None),
            column("c", 100.0, TableColumnPin::None),
            column("d", 100.0, TableColumnPin::None),
            column("f", 100.0, TableColumnPin::None),
            column("e", 100.0, TableColumnPin::End),
        ]
    }

    fn order(specs: &[ColumnSpec], raw: &[&str]) -> Vec<String> {
        normalize_order(
            specs,
            &raw.iter().map(|key| (*key).to_owned()).collect::<Vec<_>>(),
        )
    }

    #[test]
    fn order_is_normalized_and_partitioned_by_pin() {
        let specs = specs();
        assert_eq!(
            order(&specs, &["c", "a", "e", "c", "zz", "b"]),
            ["a", "c", "b", "d", "f", "e"]
        );
    }

    #[test]
    fn absolute_order_keeps_unknown_and_duplicate_keys_out() {
        let specs = specs();
        assert_eq!(
            normalize_order(&specs, &[String::from("x"), String::from("x")]),
            ["a", "b", "c", "d", "f", "e"]
        );
    }

    #[test]
    fn slot_layout_mounts_pins_and_a_buffered_middle_window() {
        let specs = specs();
        let order = order(&specs, &["a", "b", "c", "d", "f", "e"]);
        let layout = slot_layout(&specs, &order, 0, Some(2));
        assert_eq!(
            layout.slots,
            vec![
                Some("a".to_owned()),
                Some("b".to_owned()),
                Some("c".to_owned()),
                Some("d".to_owned()),
                Some("e".to_owned()),
            ],
            "start pin, visible b/c plus the trailing buffer d, end pin"
        );
        assert_eq!(layout.middle_start_slot, 1);
        assert_eq!((layout.visible_start, layout.visible_count), (0, 2));
        assert_eq!(layout.slot_of("a"), Some(0));
        assert_eq!(layout.slot_of("b"), Some(1));
        assert_eq!(layout.slot_of("c"), Some(2));
        assert_eq!(layout.slot_of("d"), Some(3));
        assert_eq!(layout.slot_of("f"), None);
        assert_eq!(layout.slot_of("e"), Some(4));

        let layout = slot_layout(&specs, &order, 1, Some(2));
        assert_eq!(
            layout.slots,
            vec![
                Some("a".to_owned()),
                Some("c".to_owned()),
                Some("d".to_owned()),
                Some("f".to_owned()),
                Some("e".to_owned()),
            ]
        );
        assert_eq!(layout.slot_of("c"), Some(1));
        assert_eq!(layout.slot_of("d"), Some(2));
        assert_eq!(layout.slot_of("f"), Some(3));
        assert_eq!(layout.slot_of("b"), None);

        let layout = slot_layout(&specs, &order, 2, Some(2));
        assert_eq!(
            layout.slots,
            vec![
                Some("a".to_owned()),
                Some("d".to_owned()),
                Some("f".to_owned()),
                None,
                Some("e".to_owned()),
            ],
            "the last window mounts the visible pair and leaves the buffer slot empty"
        );
        assert_eq!(layout.slot_of("d"), Some(1));
        assert_eq!(layout.slot_of("f"), Some(2));
        assert_eq!(layout.slot_of("c"), None);
        assert_eq!(layout.nearest_middle("c").as_deref(), Some("d"));
    }

    #[test]
    fn slot_layout_without_window_mounts_every_middle_column() {
        let specs = specs();
        let order = order(&specs, &["a", "b", "c", "d", "f", "e"]);
        let layout = slot_layout(&specs, &order, 3, None);
        assert_eq!(layout.slots.len(), 6);
        assert_eq!(layout.slot_of("f"), Some(4));
        assert_eq!(layout.visible_count, 4);
    }

    #[test]
    fn reveal_and_scroll_clamp_to_the_middle_range() {
        assert_eq!(reveal_middle(0, 2, 4, 3), 2);
        assert_eq!(reveal_middle(2, 2, 4, 0), 0);
        assert_eq!(reveal_middle(1, 2, 4, 2), 1);
        assert_eq!(scroll_middle(0, -1, 2, 4), 0);
        assert_eq!(scroll_middle(0, 1, 2, 4), 1);
        assert_eq!(scroll_middle(2, 1, 2, 4), 2);
        assert_eq!(scroll_middle(0, 1, 2, 0), 0);
    }

    #[test]
    fn drag_and_keyboard_moves_stay_inside_the_pin_group() {
        let specs = specs();
        let order = order(&specs, &["a", "b", "c", "d", "f", "e"]);
        assert_eq!(
            move_column(&order, &specs, "b", 3),
            ["a", "c", "d", "b", "f", "e"],
            "a middle column moves among middle columns"
        );
        assert_eq!(
            move_column(&order, &specs, "b", 0),
            ["a", "b", "c", "d", "f", "e"],
            "a middle column cannot cross the start pin"
        );
        assert_eq!(
            move_column(&order, &specs, "a", 5),
            ["a", "b", "c", "d", "f", "e"],
            "a start-pinned column stays in its group"
        );
        assert_eq!(
            shift_column(&order, &specs, "c", -1),
            ["a", "c", "b", "d", "f", "e"]
        );
        assert_eq!(
            shift_column(&order, &specs, "b", -1),
            ["a", "b", "c", "d", "f", "e"]
        );
    }

    #[test]
    fn width_steps_clamp_to_the_column_bounds() {
        let spec = column("a", 100.0, TableColumnPin::None);
        assert_eq!(step_width(&spec, 100.0, 1, 16.0), 116.0);
        assert_eq!(step_width(&spec, 395.0, 1, 16.0), 400.0);
        assert_eq!(step_width(&spec, 40.0, -1, 16.0), 32.0);
        assert_eq!(spec.clamp(500.0), 400.0);
    }
}
