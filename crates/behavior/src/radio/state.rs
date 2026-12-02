//! 单选组的公开状态。

use crate::roving::{RovingItem, RovingState};
use crate::selection::SelectionModel;

/// 一个单选组的可观察状态。
///
/// 导航状态（活动成员与 tab stop）来自组合的 roving 状态；已提交选择来自
/// 单选模型。`pending` 只在受控模式记录尚未被父级同步的选择提案。状态
/// 不包含渲染、焦点作用域或 `selected` 属性投影。
#[derive(Clone, Debug, PartialEq)]
pub struct RadioState<T> {
    pub(crate) roving: RovingState<T>,
    pub(crate) selection: SelectionModel<usize>,
    pub(crate) pending: Option<usize>,
    pub(crate) enabled: bool,
    pub(crate) read_only: bool,
}

impl<T> RadioState<T> {
    /// 成员列表，按调用方逻辑顺序排列。
    pub fn items(&self) -> &[RovingItem<T>] {
        self.roving.items()
    }

    /// 成员数量。
    pub fn len(&self) -> usize {
        self.roving.len()
    }

    /// 组是否没有成员。
    pub fn is_empty(&self) -> bool {
        self.roving.is_empty()
    }

    /// 按下标取成员。
    pub fn item(&self, index: usize) -> Option<&RovingItem<T>> {
        self.roving.item(index)
    }

    /// 当前活动（键盘位置）成员下标。
    pub fn active(&self) -> Option<usize> {
        self.roving.active()
    }

    /// 组内唯一的 tab stop；所有成员禁用或列表为空时返回 `None`。
    pub fn tab_stop(&self) -> Option<usize> {
        self.roving.tab_stop()
    }

    /// 当前活动成员。
    pub fn active_item(&self) -> Option<&RovingItem<T>> {
        self.roving.active_item()
    }

    /// 已选中成员下标。
    ///
    /// 受控父级同步的越界下标是 stale 值，这里返回 `None`；用
    /// [`has_stale_selection`](Self::has_stale_selection) 查询这种值。
    pub fn selected(&self) -> Option<usize> {
        self.selection
            .selected()
            .first()
            .copied()
            .filter(|index| *index < self.len())
    }

    /// 某个成员是否被选中；越界下标返回 `false`。
    pub fn is_selected(&self, index: usize) -> bool {
        index < self.len() && self.selection.is_selected(&index)
    }

    /// 选择值是否含有不在当前成员列表中的下标。
    pub fn has_stale_selection(&self) -> bool {
        self.selection
            .selected()
            .iter()
            .any(|index| *index >= self.len())
    }

    /// 尚未被父级同步的选择提案；只在受控模式出现。
    pub const fn pending(&self) -> Option<usize> {
        self.pending
    }

    /// 组是否接受用户意图。
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 组是否只读。
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// 组能否改变选择：启用且非只读。
    pub const fn can_change_selection(&self) -> bool {
        self.enabled && !self.read_only
    }

    /// 成员是否存在且启用。
    pub fn selectable(&self, index: usize) -> bool {
        self.roving
            .item(index)
            .is_some_and(|item| !item.is_disabled())
    }
}
