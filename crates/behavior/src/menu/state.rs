//! 菜单行为的公开状态与项路径查询。

use crate::roving::{RovingItem, RovingState};

use super::MenuItem;

/// 一个菜单实例的可观察状态。
///
/// `open` 是根菜单已提交的打开值；`path` 是已打开子菜单项在各级的下标，
/// 深度就是 `path.len()`；`levels` 保存每一层（根与每个打开子菜单）的
/// roving 导航状态，最深一层持有活动项。受控模式下 `pending_open` 记录
/// 尚未同步的打开/关闭请求，公开的 `open` 从不把它当成事实。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuState<T> {
    pub(crate) root: T,
    pub(crate) trigger: Option<T>,
    pub(crate) items: Vec<MenuItem<T>>,
    pub(crate) open: bool,
    pub(crate) path: Vec<usize>,
    pub(crate) levels: Vec<RovingState<T>>,
    pub(crate) pending_open: Option<bool>,
}

impl<T> MenuState<T> {
    /// 根菜单 overlay 的目标（`Open`/`Close` 命令携带它）。
    pub const fn root(&self) -> &T {
        &self.root
    }

    /// 焦点还原目标；未配置时为 `None`。
    pub const fn trigger(&self) -> Option<&T> {
        self.trigger.as_ref()
    }

    /// 根菜单是否已提交为打开。
    pub const fn is_open(&self) -> bool {
        self.open
    }

    /// 受控模式下尚未同步的打开请求：`Some(true)` 为请求打开，
    /// `Some(false)` 为请求关闭；非受控模式恒为 `None`。
    pub const fn pending_open(&self) -> Option<bool> {
        self.pending_open
    }

    /// 已打开子菜单的项下标路径。
    pub fn path(&self) -> &[usize] {
        &self.path
    }

    /// 已打开子菜单的层数；根菜单打开时深度为 0。
    pub fn depth(&self) -> usize {
        self.path.len()
    }

    /// 根层项列表。
    pub fn items(&self) -> &[MenuItem<T>] {
        &self.items
    }

    /// 根层是否没有项。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 按完整项路径取项；空路径或越界返回 `None`。
    pub fn item(&self, path: &[usize]) -> Option<&MenuItem<T>> {
        item_at(&self.items, path)
    }

    /// 某个子菜单路径下的项列表；`&[]` 是根层。
    pub fn items_at(&self, path: &[usize]) -> Option<&[MenuItem<T>]> {
        items_at_level(&self.items, path)
    }

    /// 某项是否勾选；普通动作项与子菜单项返回 `false`。
    pub fn is_checked(&self, path: &[usize]) -> bool {
        self.item(path).is_some_and(MenuItem::is_checked)
    }

    /// 最深打开层的活动项下标。
    pub fn active(&self) -> Option<usize> {
        self.levels.last().and_then(RovingState::active)
    }

    /// 最深打开层的活动项目标。
    pub fn active_target(&self) -> Option<&T> {
        self.levels
            .last()
            .and_then(RovingState::active_item)
            .map(RovingItem::target)
    }

    /// 最深打开层的导航成员；根菜单关闭时为空。
    pub fn level_items(&self) -> &[RovingItem<T>] {
        self.levels.last().map(RovingState::items).unwrap_or(&[])
    }

    /// 最深打开层的 typeahead 累积。
    pub fn typeahead_buffer(&self) -> &str {
        self.levels
            .last()
            .map(RovingState::typeahead_buffer)
            .unwrap_or("")
    }
}

/// 沿子菜单路径取得某一层的项列表。
pub(crate) fn items_at_level<'a, T>(
    items: &'a [MenuItem<T>],
    path: &[usize],
) -> Option<&'a [MenuItem<T>]> {
    let mut level = items;
    for index in path {
        let item = level.get(*index)?;
        level = item.submenu_items()?;
    }
    Some(level)
}

/// 按完整项路径取得一项。
pub(crate) fn item_at<'a, T>(items: &'a [MenuItem<T>], path: &[usize]) -> Option<&'a MenuItem<T>> {
    let (last, parents) = path.split_last()?;
    items_at_level(items, parents)?.get(*last)
}

/// 沿子菜单路径取得某一层项列表的可变引用。
pub(crate) fn items_at_level_mut<'a, T>(
    items: &'a mut Vec<MenuItem<T>>,
    path: &[usize],
) -> Option<&'a mut [MenuItem<T>]> {
    match path.split_first() {
        None => Some(items.as_mut_slice()),
        Some((index, rest)) => items
            .get_mut(*index)?
            .submenu_items_mut()
            .and_then(|children| items_at_level_mut(children, rest)),
    }
}

/// 按完整项路径取得一项的可变引用。
pub(crate) fn item_at_mut<'a, T>(
    items: &'a mut Vec<MenuItem<T>>,
    path: &[usize],
) -> Option<&'a mut MenuItem<T>> {
    let (last, parents) = path.split_last()?;
    items_at_level_mut(items, parents)?.get_mut(*last)
}
