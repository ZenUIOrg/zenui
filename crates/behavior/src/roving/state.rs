//! roving 行为的公开状态。

use zenui_runtime::{RovingFocus, RovingMemory, Typeahead};

use super::RovingItem;

/// 一个 roving 组的可观察状态。
///
/// 状态保存 runtime `RovingFocus` 模型（活动下标、首选与记忆策略）、成员
/// 列表与 typeahead 累积。它不保存渲染或运行时状态，也不读取时钟；
/// `tab_stop` 查询不改变状态，组件据此给唯一成员设置 tab stop。
#[derive(Clone, Debug, PartialEq)]
pub struct RovingState<T> {
    pub(crate) focus: RovingFocus,
    pub(crate) items: Vec<RovingItem<T>>,
    pub(crate) typeahead: Typeahead,
}

impl<T> RovingState<T> {
    /// 当前活动成员下标；尚未移动或聚焦时为 `None`。
    ///
    /// 活动成员可能因成员更新而指向一个禁用项；唯一 tab stop 仍由
    /// [`tab_stop`](Self::tab_stop) 解析。
    pub const fn active(&self) -> Option<usize> {
        self.focus.active()
    }

    /// 组内唯一的 tab stop。
    ///
    /// 按记忆策略解析：记忆成员可用时优先；否则用首选成员；都不可用时用
    /// 第一个启用成员。所有成员禁用或列表为空时返回 `None`。查询不改变
    /// 活动成员。
    pub fn tab_stop(&self) -> Option<usize> {
        let mut focus = self.focus;
        focus.tab_stop(|index| self.items.get(index).is_none_or(RovingItem::is_disabled))
    }

    /// 成员列表，按调用方的逻辑顺序排列。
    pub fn items(&self) -> &[RovingItem<T>] {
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
    pub fn item(&self, index: usize) -> Option<&RovingItem<T>> {
        self.items.get(index)
    }

    /// 当前活动成员；下标失效时为 `None`。
    pub fn active_item(&self) -> Option<&RovingItem<T>> {
        self.active().and_then(|index| self.items.get(index))
    }

    /// 当前 typeahead 累积的查询串。
    pub fn typeahead_buffer(&self) -> &str {
        self.typeahead.buffer()
    }

    /// 首选成员。
    pub const fn preferred(&self) -> Option<usize> {
        self.focus.preferred()
    }

    /// tab stop 记忆策略。
    pub const fn memory(&self) -> RovingMemory {
        self.focus.memory()
    }
}
