//! 展开/折叠行为的公开状态。

use super::DisclosureItem;

/// 一个展开组的可观察状态。
///
/// `open` 是父级或行为已提交的展开值；`pending` 只在受控模式下记录尚未
/// 同步的请求（`Some(true)` 表示已请求展开，`Some(false)` 表示已请求
/// 收起）。公开状态从不把请求当成已提交值。
#[derive(Clone, Debug, PartialEq)]
pub struct DisclosureState<T> {
    pub(crate) items: Vec<DisclosureItem<T>>,
    pub(crate) open: Vec<bool>,
    pub(crate) pending: Vec<Option<bool>>,
}

impl<T> DisclosureState<T> {
    /// 成员列表，按调用方的逻辑顺序排列。
    pub fn items(&self) -> &[DisclosureItem<T>] {
        &self.items
    }

    /// 成员数量。
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// 组是否没有成员。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 按下标取成员。
    pub fn item(&self, index: usize) -> Option<&DisclosureItem<T>> {
        self.items.get(index)
    }

    /// 某项是否已展开；越界下标返回 `false`。
    pub fn is_open(&self, index: usize) -> bool {
        self.open.get(index).copied().unwrap_or(false)
    }

    /// 某项是否启用；越界下标返回 `false`。
    pub fn is_enabled(&self, index: usize) -> bool {
        self.items
            .get(index)
            .is_some_and(|item| !item.is_disabled())
    }

    /// 用户能否切换该项：成员存在且启用。
    pub fn can_toggle(&self, index: usize) -> bool {
        self.is_enabled(index)
    }

    /// 当前已展开项的个数。
    pub fn open_count(&self) -> usize {
        self.open.iter().filter(|open| **open).count()
    }

    /// 已展开项的下标，按逻辑顺序排列。
    pub fn open_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.open
            .iter()
            .enumerate()
            .filter_map(|(index, open)| open.then_some(index))
    }

    /// 某项尚未同步的展开请求。
    ///
    /// 只有受控模式会产生待同步值；`SetExpanded` 同步后清除。适配器可据此
    /// 呈现“请求中”状态，但不应把它当成已展开值。
    pub fn pending(&self, index: usize) -> Option<bool> {
        self.pending.get(index).copied().flatten()
    }
}
