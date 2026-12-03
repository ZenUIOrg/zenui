//! 数据网格的排序模型：稳定多列排序与 Store 顺序簿记。
//!
//! 排序不按下标保存状态：排序键是列键与方向，结果是从“排序基准顺序”
//! 出发的稳定排列。基准顺序只在没有排序时等于 Store 顺序；进入排序时把
//! 当前显示顺序冻结为基准，之后列键增删与成员变化都从基准重新推导，因此
//! 受控排序被父级拒绝或改回时能精确还原。
//!
//! 组件把推导出的显示顺序写回 Store 顺序（Store 是行顺序的唯一权威）。
//! 顺序簿记区分“自己写回的顺序”与外部重排：外部重排在没有排序时直接成为
//! 新基准，在有排序时先被吸收为基准再立即按排序键重排。

use std::cmp::Ordering;
use std::collections::HashSet;

use crate::table::{TableRow, TableRowKey};

use super::columns::ColumnSpec;
use super::entry::{DataGridCompare, DataGridSortDirection, DataGridSortKey};

/// 稳定排序：从基准顺序推导完整显示顺序。
///
/// 未知列键与重复列键忽略（重复保留第一次出现）；`compare` 覆盖对应列的
/// 默认单元格文本比较。行缺失时从结果里移除，不伪造选择或焦点。
pub(crate) fn sorted_order(
    base: &[TableRowKey],
    specs: &[ColumnSpec],
    keys: &[DataGridSortKey],
    row_of: impl Fn(TableRowKey) -> Option<TableRow>,
    compare: Option<&DataGridCompare>,
) -> Vec<TableRowKey> {
    let mut seen = HashSet::new();
    let active: Vec<(usize, String, DataGridSortDirection)> = keys
        .iter()
        .filter(|key| seen.insert(key.column().to_owned()))
        .filter_map(|key| {
            let spec = specs.iter().find(|spec| spec.key == key.column())?;
            Some((spec.index, spec.key.clone(), key.direction()))
        })
        .collect();
    let mut rows: Vec<(TableRowKey, TableRow, Vec<String>)> = base
        .iter()
        .filter_map(|key| {
            let row = row_of(*key)?;
            let values = active
                .iter()
                .map(|(index, _, _)| {
                    row.cells()
                        .get(*index)
                        .map_or_else(String::new, |cell| cell.trim().to_lowercase())
                })
                .collect();
            Some((*key, row, values))
        })
        .collect();
    if active.is_empty() {
        return rows.into_iter().map(|(key, _, _)| key).collect();
    }
    rows.sort_by(|(_, left_row, left_values), (_, right_row, right_values)| {
        for (slot, (_, column, direction)) in active.iter().enumerate() {
            let ordering = match compare {
                Some(compare) => compare.call(column, left_row, right_row),
                None => left_values[slot].cmp(&right_values[slot]),
            };
            let ordering = match direction {
                DataGridSortDirection::Ascending => ordering,
                DataGridSortDirection::Descending => ordering.reverse(),
            };
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        Ordering::Equal
    });
    rows.into_iter().map(|(key, _, _)| key).collect()
}

/// Store 顺序簿记：基准顺序、上一次写回的显示顺序与外部重排吸收。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OrderBook {
    base: Vec<TableRowKey>,
    applied: Vec<TableRowKey>,
}

impl OrderBook {
    /// 以初始 Store 顺序构造。
    pub(crate) fn new(initial: Vec<TableRowKey>) -> Self {
        Self {
            applied: initial.clone(),
            base: initial,
        }
    }

    /// 排序基准顺序。
    pub(crate) fn base(&self) -> &[TableRowKey] {
        &self.base
    }

    /// 上一次写回（或观察到）的 Store 顺序。
    #[cfg(test)]
    pub(crate) fn applied(&self) -> &[TableRowKey] {
        &self.applied
    }

    /// 观察 Store 当前顺序；返回基准是否改变。
    ///
    /// - 与上一次写回的顺序相同：没有变化。
    /// - 键集合相同但顺序不同：外部重排，当前顺序成为新基准。
    /// - 键集合变化：保留基准里存活键的相对顺序，新键按当前 Store 顺序
    ///   插到最近的前驱之后；成员删除不会留在基准里。
    pub(crate) fn observe(&mut self, current: &[TableRowKey]) -> bool {
        if current == self.applied.as_slice() {
            return false;
        }
        let current_set: HashSet<TableRowKey> = current.iter().copied().collect();
        let applied_set: HashSet<TableRowKey> = self.applied.iter().copied().collect();
        if current_set == applied_set {
            self.base = current.to_vec();
            self.applied = current.to_vec();
            return true;
        }
        let mut merged: Vec<TableRowKey> = self
            .base
            .iter()
            .copied()
            .filter(|key| current_set.contains(key))
            .collect();
        let mut merged_set: HashSet<TableRowKey> = merged.iter().copied().collect();
        for (position, key) in current.iter().enumerate() {
            if merged_set.contains(key) {
                continue;
            }
            let insert_at = current[..position]
                .iter()
                .rev()
                .find(|candidate| merged_set.contains(candidate))
                .and_then(|anchor| merged.iter().position(|candidate| candidate == anchor))
                .map_or(0, |index| index + 1);
            merged.insert(insert_at, *key);
            merged_set.insert(*key);
        }
        self.base = merged;
        self.applied = current.to_vec();
        true
    }

    /// 记录组件写回的显示顺序。
    pub(crate) fn record_applied(&mut self, order: Vec<TableRowKey>) {
        self.applied = order;
    }

    /// 用当前 Store 顺序重置基准（进入排序时冻结显示顺序）。
    pub(crate) fn freeze_base(&mut self, current: Vec<TableRowKey>) {
        self.applied = current.clone();
        self.base = current;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(raw: &[u64]) -> Vec<TableRowKey> {
        raw.iter().copied().map(TableRowKey::from).collect()
    }

    #[test]
    fn observing_an_external_reorder_replaces_the_base() {
        let mut book = OrderBook::new(keys(&[0, 1, 2]));
        assert!(book.observe(&keys(&[2, 0, 1])));
        assert_eq!(book.base(), keys(&[2, 0, 1]));
        assert_eq!(book.applied(), keys(&[2, 0, 1]));
        assert!(!book.observe(&keys(&[2, 0, 1])));
    }

    #[test]
    fn membership_changes_merge_without_losing_the_base_order() {
        let mut book = OrderBook::new(keys(&[0, 1, 2]));
        // 行 1 删除，行 3 在 Store 顺序里排在行 2 之后。
        assert!(book.observe(&keys(&[0, 2, 3])));
        assert_eq!(book.base(), keys(&[0, 2, 3]));
        // 行 0 删除、行 1 重新加入在末尾：基准保留存活键的相对顺序。
        let mut book = OrderBook::new(keys(&[0, 1, 2]));
        assert!(book.observe(&keys(&[2, 1])));
        assert_eq!(book.base(), keys(&[1, 2]));
        let mut book = OrderBook::new(keys(&[0, 1, 2]));
        assert!(book.observe(&keys(&[3, 0, 2])));
        assert_eq!(book.base(), keys(&[3, 0, 2]));
    }

    #[test]
    fn a_component_reorder_is_not_an_external_reorder() {
        let mut book = OrderBook::new(keys(&[0, 1, 2]));
        book.record_applied(keys(&[2, 1, 0]));
        assert!(!book.observe(&keys(&[2, 1, 0])));
        assert_eq!(book.base(), keys(&[0, 1, 2]));
    }

    #[test]
    fn freezing_the_base_uses_the_displayed_order() {
        let mut book = OrderBook::new(keys(&[0, 1, 2]));
        book.record_applied(keys(&[1, 0, 2]));
        book.freeze_base(keys(&[1, 0, 2]));
        assert_eq!(book.base(), keys(&[1, 0, 2]));
    }
}
