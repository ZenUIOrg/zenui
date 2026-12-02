//! tabs 行为的公开状态。

use zenui_runtime::RovingMemory;

use crate::roving::{RovingItem, RovingState};
use crate::selection::SelectionModel;

/// 一个 tablist 的可观察状态。
///
/// 导航状态（活动 tab 与 tab stop）来自组合的 roving 状态；选择值是单项
/// 选择模型的已提交值。两者独立保存：手动激活模式下焦点可以移动而选择
/// 不变。状态不包含渲染、焦点作用域或 `aria-selected` 投影。
#[derive(Clone, Debug, PartialEq)]
pub struct TabsState<T> {
    pub(crate) roving: RovingState<T>,
    pub(crate) selection: SelectionModel<usize>,
}

impl<T> TabsState<T> {
    /// tab 列表，按调用方的逻辑顺序排列。
    pub fn items(&self) -> &[RovingItem<T>] {
        self.roving.items()
    }

    /// tab 数量。
    pub fn len(&self) -> usize {
        self.roving.len()
    }

    /// tablist 是否没有 tab。
    pub fn is_empty(&self) -> bool {
        self.roving.is_empty()
    }

    /// 按下标取 tab。
    pub fn item(&self, index: usize) -> Option<&RovingItem<T>> {
        self.roving.item(index)
    }

    /// 当前活动（键盘位置）tab 下标。
    pub fn active(&self) -> Option<usize> {
        self.roving.active()
    }

    /// 组内唯一的 tab stop。
    ///
    /// 按 roving 记忆策略解析并跳过禁用 tab；组件据此给唯一 tab 设置
    /// `tab-index="0"`，其余设为 `-1`。
    pub fn tab_stop(&self) -> Option<usize> {
        self.roving.tab_stop()
    }

    /// 当前活动 tab。
    pub fn active_item(&self) -> Option<&RovingItem<T>> {
        self.roving.active_item()
    }

    /// 已选中的 tab 下标。
    ///
    /// 受控父级同步的越界下标是 stale 值，这里返回 `None`；用
    /// [`has_stale_selection`](Self::has_stale_selection) 查询是否存在这种
    /// 值。选择值从不会被静默丢弃。
    pub fn selected(&self) -> Option<usize> {
        self.selection
            .selected()
            .first()
            .copied()
            .filter(|index| *index < self.len())
    }

    /// 某个 tab 是否被选中；越界下标返回 `false`。
    pub fn is_selected(&self, index: usize) -> bool {
        index < self.len() && self.selection.is_selected(&index)
    }

    /// 选择值是否含有不在当前列表中的下标。
    pub fn has_stale_selection(&self) -> bool {
        self.selection
            .selected()
            .iter()
            .any(|index| *index >= self.len())
    }

    /// 当前 typeahead 累积的查询串。
    pub fn typeahead_buffer(&self) -> &str {
        self.roving.typeahead_buffer()
    }

    /// 首选 tab（tab stop 的首选起点）。
    pub const fn preferred(&self) -> Option<usize> {
        self.roving.preferred()
    }

    /// tab stop 记忆策略。
    pub const fn memory(&self) -> RovingMemory {
        self.roving.memory()
    }
}
