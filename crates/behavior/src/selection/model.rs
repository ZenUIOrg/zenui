//! 以稳定项键为中心的选择状态与过渡。

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use zenui_view::Modifiers;

use super::event::{SelectionEvent, SelectionMove, SelectionOutcome, SelectionUpdate};

/// 选择模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SelectionMode {
    /// 至多选择一个项；替换、切换与范围都折叠为替换。
    Single,
    /// 可以同时选择多个项，支持切换与增量范围。
    Multiple,
}

impl SelectionMode {
    /// 是否是单选。
    pub const fn is_single(self) -> bool {
        matches!(self, Self::Single)
    }

    /// 是否是多选。
    pub const fn is_multiple(self) -> bool {
        matches!(self, Self::Multiple)
    }
}

/// 选择值的所有权。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SelectionOwnership {
    /// 模型拥有选择值：交互过渡直接提交。
    Uncontrolled,
    /// 父级拥有选择值：交互过渡只生成提案，父级经
    /// [`SelectionModel::set_selected`] 同步最终值。
    Controlled,
}

impl SelectionOwnership {
    /// 是否是受控所有权。
    pub const fn is_controlled(self) -> bool {
        matches!(self, Self::Controlled)
    }
}

/// 选择模型中的一个项。
///
/// 项以稳定键标识；键必须在同一模型中唯一。重复键在
/// [`SelectionModel::set_items`] 中按第一次出现保留，后续重复被丢弃。
/// 禁用项仍然是模型的一部分，但交互过渡不会选择它，范围与全选跳过它。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SelectionItem<K> {
    key: K,
    disabled: bool,
}

impl<K> SelectionItem<K> {
    /// 创建一个启用项。
    pub const fn new(key: K) -> Self {
        Self {
            key,
            disabled: false,
        }
    }

    /// 创建一个禁用项。
    pub const fn disabled(key: K) -> Self {
        Self {
            key,
            disabled: true,
        }
    }

    /// 按标志创建项。
    pub const fn with_disabled(key: K, disabled: bool) -> Self {
        Self { key, disabled }
    }

    /// 项的稳定键。
    pub const fn key(&self) -> &K {
        &self.key
    }

    /// 项是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }
}

impl<K> From<K> for SelectionItem<K> {
    fn from(key: K) -> Self {
        Self::new(key)
    }
}

/// 以稳定项键为中心的选择状态机。
///
/// 模型只保存键、禁用标记、选择值、active 与 anchor，不保存下标或元素
/// 引用。项重排或过滤后选择值保持不变；只有 active 与 anchor 按存活键
/// 重定位。禁用、空列表与 stale 键都在模型内闭合。
///
/// 过渡不分配命令、不访问 runtime、renderer 或宿主：适配器读取
/// [`selected`](Self::selected)、[`active`](Self::active) 与
/// [`anchor`](Self::anchor) 呈现状态，把 [`SelectionUpdate::selection`]
/// 交给受控父级或辅助技术。
#[derive(Clone, Debug)]
pub struct SelectionModel<K> {
    mode: SelectionMode,
    ownership: SelectionOwnership,
    items: Vec<SelectionItem<K>>,
    /// 保留的项键到下标索引；与 `items` 同步，令查找与过期检测均摊 O(1)。
    positions: HashMap<K, usize>,
    selected: Vec<K>,
    // `selected` 的成员索引；两者始终同步，比较时只使用 `selected`，
    // 这样相等性不依赖键的 Hash/集合迭代顺序。
    selected_set: HashSet<K>,
    active: Option<K>,
    anchor: Option<K>,
}

impl<K: PartialEq> PartialEq for SelectionModel<K> {
    fn eq(&self, other: &Self) -> bool {
        self.mode == other.mode
            && self.ownership == other.ownership
            && self.items == other.items
            && self.selected == other.selected
            && self.active == other.active
            && self.anchor == other.anchor
    }
}

impl<K: Eq> Eq for SelectionModel<K> {}

impl<K> SelectionModel<K> {
    /// 新建没有项、没有选择的非受控模型。
    pub fn new(mode: SelectionMode) -> Self {
        Self::with_ownership(mode, SelectionOwnership::Uncontrolled)
    }

    /// 新建指定模式和所有权的空模型。
    ///
    /// 所有权在构造后固定：受控模型由父级同步选择值，非受控模型由交互
    /// 过渡提交选择值。两者共享同一套 active/anchor 语义。
    pub fn with_ownership(mode: SelectionMode, ownership: SelectionOwnership) -> Self {
        Self {
            mode,
            ownership,
            items: Vec::new(),
            positions: HashMap::new(),
            selected: Vec::new(),
            selected_set: HashSet::new(),
            active: None,
            anchor: None,
        }
    }

    /// 选择模式。
    pub const fn mode(&self) -> SelectionMode {
        self.mode
    }

    /// 选择值的所有权。
    pub const fn ownership(&self) -> SelectionOwnership {
        self.ownership
    }

    /// 选择值是否由父级控制。
    pub const fn is_controlled(&self) -> bool {
        self.ownership.is_controlled()
    }

    /// 当前项列表，按传入顺序排列并已去除重复键。
    pub fn items(&self) -> &[SelectionItem<K>] {
        &self.items
    }

    /// 当前选择值，按稳定选择顺序排列。
    ///
    /// 受控模式下是父级最近一次同步的值；交互过渡的提案只出现在
    /// [`SelectionUpdate::selection`] 中。
    pub fn selected(&self) -> &[K] {
        &self.selected
    }

    /// 当前 active（高亮/键盘位置）键。
    ///
    /// active 是模型的本地状态，即使受控模式也由交互过渡直接移动；它不
    /// 等于选择值，也不等于真实焦点。
    pub fn active(&self) -> Option<&K> {
        self.active.as_ref()
    }

    /// 当前范围原点键。
    ///
    /// anchor 由替换/切换手势设置，范围扩展不移动它；项更新使 anchor
    /// 缺失时退回 active。
    pub fn anchor(&self) -> Option<&K> {
        self.anchor.as_ref()
    }

    /// 项列表是否为空。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

impl<K: Clone + Eq + Hash> SelectionModel<K> {
    /// 用初始项创建模型；重复键按第一次出现保留。
    pub fn with_items(
        mode: SelectionMode,
        items: impl IntoIterator<Item = SelectionItem<K>>,
    ) -> Self {
        let mut model = Self::new(mode);
        model.set_items(items);
        model
    }

    /// 新建受控模型；交互过渡只生成选择提案。
    pub fn controlled(mode: SelectionMode) -> Self {
        Self::with_ownership(mode, SelectionOwnership::Controlled)
    }

    /// 项在列表中的下标。
    ///
    /// 下标只对当前项列表有效；选择与 anchor 始终以键保存，重排后调用方
    /// 不应复用旧下标。
    pub fn position(&self, key: &K) -> Option<usize> {
        self.item_index(key)
    }

    /// 键是否在当前项列表中，且未被禁用。
    pub fn is_selectable(&self, key: &K) -> bool {
        self.valid_position(key).is_some()
    }

    /// 键是否在已提交选择中。
    pub fn is_selected(&self, key: &K) -> bool {
        self.selected_set.contains(key)
    }

    /// 已选择但不在当前项列表中的键，按选择顺序返回。
    ///
    /// 过滤、删除与受控父级传入的未知键都会出现在这里。模型从不静默
    /// 丢弃它们；适配器决定是否保留、显示为已选或显式清理。
    pub fn stale_selected(&self) -> Vec<K> {
        self.selected
            .iter()
            .filter(|key| !self.positions.contains_key(*key))
            .cloned()
            .collect()
    }

    /// 是否存在 stale 选择键。
    pub fn has_stale_selected(&self) -> bool {
        self.selected
            .iter()
            .any(|key| !self.positions.contains_key(key))
    }

    /// 替换项列表并重定位 active/anchor。
    ///
    /// - 重复键保留第一次出现，后续重复被丢弃。
    /// - 选择值完全不变：过滤或删除不会静默取消选择，缺失键经
    ///   [`stale_selected`](Self::stale_selected) 查询。
    /// - active 键仍存活且启用时保持；仍存活但变为禁用时移到最近启用项；
    ///   被移除时按旧下标在剩余项中找最近启用项。没有启用项时清空。
    /// - anchor 键仍存活时保持（即使禁用）；缺失时退回重定位后的 active。
    pub fn set_items(&mut self, items: impl IntoIterator<Item = SelectionItem<K>>) {
        let previous_active = self.active.as_ref().and_then(|key| self.item_index(key));
        let mut next = Vec::new();
        let mut positions = HashMap::new();
        for item in items {
            if positions.contains_key(&item.key) {
                continue;
            }
            positions.insert(item.key.clone(), next.len());
            next.push(item);
        }
        let active = match self.active.take() {
            None => None,
            Some(key) => match positions.get(&key).copied() {
                Some(position) if !next[position].disabled => Some(next[position].key.clone()),
                Some(position) => nearest_enabled(&next, position),
                None => nearest_enabled(&next, previous_active.unwrap_or(0)),
            },
        };
        self.anchor = match self.anchor.take() {
            Some(key) if positions.contains_key(&key) => Some(key),
            _ => active.clone(),
        };
        self.active = active;
        self.items = next;
        self.positions = positions;
    }

    /// 用父级或程序提供的值替换已提交选择。
    ///
    /// 值按传入顺序保存，重复键去重。未知键与禁用键都不会被过滤：受控
    /// 值以父级为权威，缺失项经 [`stale_selected`](Self::stale_selected)
    /// 暴露。单选模式收到多个不同键时返回
    /// [`SelectionOutcome::Unsupported`]，不改变当前值，避免静默丢弃键。
    /// active 与 anchor 不受影响。
    pub fn set_selected(&mut self, keys: impl IntoIterator<Item = K>) -> SelectionUpdate<K> {
        let mut incoming = Vec::new();
        let mut seen = HashSet::new();
        for key in keys {
            if seen.insert(key.clone()) {
                incoming.push(key);
            }
        }
        if self.mode.is_single() && incoming.len() > 1 {
            return SelectionUpdate::new(
                self.selected.clone(),
                SelectionOutcome::Unsupported,
                false,
            );
        }
        if self.same_selection(&incoming) {
            return SelectionUpdate::new(self.selected.clone(), SelectionOutcome::Unchanged, false);
        }
        self.selected_set = incoming.iter().cloned().collect();
        self.selected = incoming;
        SelectionUpdate::new(self.selected.clone(), SelectionOutcome::Applied, true)
    }

    /// 把 active 移到给定键；不改变选择与 anchor。
    ///
    /// 禁用或不在项列表中的键被忽略。
    pub fn set_active(&mut self, key: K) -> SelectionUpdate<K> {
        if self.valid_position(&key).is_none() {
            return self.result(SelectionOutcome::Ignored);
        }
        let moved = self.active.as_ref() != Some(&key);
        self.active = Some(key);
        self.result(if moved {
            SelectionOutcome::Applied
        } else {
            SelectionOutcome::Unchanged
        })
    }

    /// 清除 active，保留选择与 anchor。
    pub fn clear_active(&mut self) {
        self.active = None;
    }

    /// 供同模块上层列表引擎同步或保留既有范围选择锚点。
    pub(super) fn set_anchor(&mut self, anchor: Option<K>) {
        self.anchor = anchor;
    }

    /// 把选择替换为单个项，并把 active 与 anchor 移到它。
    ///
    /// 禁用或缺失的项被忽略。
    pub fn replace(&mut self, key: K) -> SelectionUpdate<K> {
        if self.valid_position(&key).is_none() {
            return self.result(SelectionOutcome::Ignored);
        }
        let moved = self.active.as_ref() != Some(&key) || self.anchor.as_ref() != Some(&key);
        self.active = Some(key.clone());
        self.anchor = Some(key.clone());
        self.commit(vec![key], moved)
    }

    /// 切换单个项并保留其它已选项。
    ///
    /// 多选模式下已选则移除、未选则追加；单选模式折叠为
    /// [`replace`](Self::replace)，因此不会把选择切空。active 与 anchor
    /// 移到被切换的项。
    pub fn toggle(&mut self, key: K) -> SelectionUpdate<K> {
        if self.valid_position(&key).is_none() {
            return self.result(SelectionOutcome::Ignored);
        }
        let moved = self.active.as_ref() != Some(&key) || self.anchor.as_ref() != Some(&key);
        self.active = Some(key.clone());
        self.anchor = Some(key.clone());
        match self.mode {
            SelectionMode::Single => self.commit(vec![key], moved),
            SelectionMode::Multiple => {
                if self.ownership == SelectionOwnership::Uncontrolled {
                    if self.selected_set.remove(&key) {
                        self.selected.retain(|selected| selected != &key);
                    } else {
                        self.selected_set.insert(key.clone());
                        self.selected.push(key);
                    }
                    return SelectionUpdate::new(
                        self.selected.clone(),
                        SelectionOutcome::Applied,
                        true,
                    );
                }
                let mut next = self.selected.clone();
                if self.selected_set.contains(&key) {
                    next.retain(|selected| selected != &key);
                } else {
                    next.push(key);
                }
                self.commit(next, moved)
            }
        }
    }

    /// 从 anchor 扩展到目标项。
    ///
    /// 目标必须存在且启用，否则忽略。单选模式折叠为替换。多选模式下
    /// 范围按项顺序包含两端；禁用项被跳过。`additive` 为真时范围与既有
    /// 选择合并，否则替换选择。anchor 缺失时退回当前 active；两者都缺失
    /// 时目标自身成为 anchor。扩展不移动已有 anchor，因此连续
    /// Shift 点击共享同一原点。
    pub fn extend(&mut self, key: K, additive: bool) -> SelectionUpdate<K> {
        let Some(target) = self.valid_position(&key) else {
            return self.result(SelectionOutcome::Ignored);
        };
        if self.mode.is_single() {
            return self.replace(key);
        }
        let (origin_position, adopt_anchor) =
            match self.anchor.as_ref().and_then(|key| self.item_index(key)) {
                Some(position) => (position, false),
                None => match self.active.as_ref().and_then(|key| self.item_index(key)) {
                    Some(position) => (position, true),
                    None => (target, true),
                },
            };
        if adopt_anchor {
            self.anchor = Some(self.items[origin_position].key.clone());
        }
        let range = self.range(origin_position, target);
        let proposal = if additive { self.union(range) } else { range };
        let active = self.items[target].key.clone();
        let moved = self.active.as_ref() != Some(&active);
        self.active = Some(active);
        self.commit(proposal, moved)
    }

    /// 选择全部启用项，并与既有选择合并。
    ///
    /// 被过滤掉或已移除的已选键保留在结果中。单选模式返回
    /// [`SelectionOutcome::Unsupported`]；没有启用项时返回
    /// [`SelectionOutcome::Unchanged`]。active 与 anchor 不变。
    pub fn select_all(&mut self) -> SelectionUpdate<K> {
        if self.mode.is_single() {
            return self.result(SelectionOutcome::Unsupported);
        }
        let enabled: Vec<K> = self
            .items
            .iter()
            .filter(|item| !item.disabled)
            .map(|item| item.key.clone())
            .collect();
        let proposal = self.union(enabled);
        self.commit(proposal, false)
    }

    /// 清空选择；active 与 anchor 保持不变。
    pub fn clear(&mut self) -> SelectionUpdate<K> {
        self.commit(Vec::new(), false)
    }

    /// 按导航动作移动 active，并在 Shift 时扩展选择。
    ///
    /// 禁用项被跳过，边界不循环。无 Shift 时多选模式只移动 active，
    /// 单选模式让选择跟随 active。Shift 扩展从 anchor 到目标；Control 或
    /// Meta 同时按下时与既有选择合并。没有可用项时返回
    /// [`SelectionOutcome::Ignored`]，已在边界时返回
    /// [`SelectionOutcome::Unchanged`]。
    pub fn move_active(
        &mut self,
        motion: SelectionMove,
        modifiers: Modifiers,
    ) -> SelectionUpdate<K> {
        let Some(target) = self.step(motion) else {
            let has_enabled = self.items.iter().any(|item| !item.disabled);
            return self.result(if has_enabled {
                SelectionOutcome::Unchanged
            } else {
                SelectionOutcome::Ignored
            });
        };
        let extend = modifiers.shift() && self.mode.is_multiple();
        if !extend {
            let key = self.items[target].key.clone();
            if self.mode.is_single() {
                let moved =
                    self.active.as_ref() != Some(&key) || self.anchor.as_ref() != Some(&key);
                self.active = Some(key.clone());
                self.anchor = Some(key.clone());
                return self.commit(vec![key], moved);
            }
            let moved = self.active.as_ref() != Some(&key);
            self.active = Some(key);
            return self.commit(self.selected.clone(), moved);
        }
        let additive = modifiers.control() || modifiers.meta();
        let origin = match self.anchor.as_ref().and_then(|key| self.item_index(key)) {
            Some(position) => Some((position, false)),
            None => self
                .active
                .as_ref()
                .and_then(|key| self.item_index(key))
                .map(|position| (position, true)),
        };
        let (origin_position, adopt_anchor) = match origin {
            Some(origin) => origin,
            None => (target, false),
        };
        if adopt_anchor || self.anchor.is_none() {
            self.anchor = Some(self.items[origin_position].key.clone());
        }
        let range = self.range(origin_position, target);
        let proposal = if additive { self.union(range) } else { range };
        let active = self.items[target].key.clone();
        let moved = self.active.as_ref() != Some(&active);
        self.active = Some(active);
        self.commit(proposal, moved)
    }

    /// 把指针点击映射成选择意图。
    ///
    /// 无修饰键替换选择；Control 或 Meta 切换；Shift 扩展范围。Shift 与
    /// Control/Meta 同时按下时范围与既有选择合并。
    pub fn pointer(&mut self, key: K, modifiers: Modifiers) -> SelectionUpdate<K> {
        let toggle = modifiers.control() || modifiers.meta();
        if modifiers.shift() {
            self.extend(key, toggle)
        } else if toggle {
            self.toggle(key)
        } else {
            self.replace(key)
        }
    }

    /// 把键盘激活（Space/Enter）映射成选择意图。
    ///
    /// Shift 扩展范围；否则多选模式切换该项、单选模式替换选择。Control
    /// 或 Meta 与 Shift 同时按下时范围与既有选择合并。
    pub fn keyboard(&mut self, key: K, modifiers: Modifiers) -> SelectionUpdate<K> {
        let toggle = modifiers.control() || modifiers.meta();
        if modifiers.shift() {
            self.extend(key, toggle)
        } else if self.mode.is_multiple() {
            self.toggle(key)
        } else {
            self.replace(key)
        }
    }

    /// 应用一个选择意图。
    pub fn apply(&mut self, event: SelectionEvent<K>) -> SelectionUpdate<K> {
        match event {
            SelectionEvent::SetActive(key) => self.set_active(key),
            SelectionEvent::MoveActive { motion, modifiers } => self.move_active(motion, modifiers),
            SelectionEvent::Pointer { key, modifiers } => self.pointer(key, modifiers),
            SelectionEvent::Keyboard { key, modifiers } => self.keyboard(key, modifiers),
            SelectionEvent::Replace(key) => self.replace(key),
            SelectionEvent::Toggle(key) => self.toggle(key),
            SelectionEvent::Extend { key, additive } => self.extend(key, additive),
            SelectionEvent::SelectAll => self.select_all(),
            SelectionEvent::Clear => self.clear(),
        }
    }

    /// 键在当前项列表中的下标（均摊 O(1)）。
    fn item_index(&self, key: &K) -> Option<usize> {
        self.positions.get(key).copied()
    }

    /// 已存在且启用的项下标。
    fn valid_position(&self, key: &K) -> Option<usize> {
        self.item_index(key)
            .filter(|position| !self.items[*position].disabled)
    }

    /// 当前选择是否与给定键集合相同；顺序不同视为相同。
    fn same_selection(&self, keys: &[K]) -> bool {
        keys.len() == self.selected.len() && keys.iter().all(|key| self.selected_set.contains(key))
    }

    /// 把既有选择与给定键按顺序合并；既有键保持原序。
    fn union(&self, keys: Vec<K>) -> Vec<K> {
        let mut seen = self.selected_set.clone();
        let mut next = self.selected.clone();
        for key in keys {
            if seen.insert(key.clone()) {
                next.push(key);
            }
        }
        next
    }

    /// 项顺序中 `from` 与 `to` 之间（含两端）的启用键。
    fn range(&self, from: usize, to: usize) -> Vec<K> {
        let (start, end) = if from <= to { (from, to) } else { (to, from) };
        self.items[start..=end]
            .iter()
            .filter(|item| !item.disabled)
            .map(|item| item.key.clone())
            .collect()
    }

    /// 按导航动作寻找下一个启用项下标；不循环。
    fn step(&self, motion: SelectionMove) -> Option<usize> {
        match motion {
            SelectionMove::First => (0..self.items.len()).find(|position| self.enabled(*position)),
            SelectionMove::Last => (0..self.items.len())
                .rev()
                .find(|position| self.enabled(*position)),
            SelectionMove::Next => {
                let start = self
                    .active
                    .as_ref()
                    .and_then(|key| self.item_index(key))
                    .map_or(0, |position| position + 1);
                (start..self.items.len()).find(|position| self.enabled(*position))
            }
            SelectionMove::Previous => {
                let end = self
                    .active
                    .as_ref()
                    .and_then(|key| self.item_index(key))
                    .unwrap_or(self.items.len());
                (0..end).rev().find(|position| self.enabled(*position))
            }
        }
    }

    fn enabled(&self, position: usize) -> bool {
        self.items.get(position).is_some_and(|item| !item.disabled)
    }

    /// 生成结果：选择值取当前已提交值。
    fn result(&self, outcome: SelectionOutcome) -> SelectionUpdate<K> {
        SelectionUpdate::new(self.selected.clone(), outcome, false)
    }

    /// 提交或提案一个选择值，并报告状态是否整体变化。
    ///
    /// 非受控模式写入模型，受控模式只把提案放进结果。
    fn commit(&mut self, proposal: Vec<K>, moved: bool) -> SelectionUpdate<K> {
        if !self.same_selection(&proposal) {
            if self.ownership == SelectionOwnership::Uncontrolled {
                self.selected_set = proposal.iter().cloned().collect();
                self.selected = proposal.clone();
            }
            return SelectionUpdate::new(proposal, SelectionOutcome::Applied, true);
        }
        self.result(if moved {
            SelectionOutcome::Applied
        } else {
            SelectionOutcome::Unchanged
        })
    }
}

/// 从 `position` 开始向前、再向后寻找第一个启用项。
fn nearest_enabled<K: Clone>(items: &[SelectionItem<K>], position: usize) -> Option<K> {
    if items.is_empty() {
        return None;
    }
    let position = position.min(items.len() - 1);
    if !items[position].disabled {
        return Some(items[position].key.clone());
    }
    items
        .iter()
        .skip(position + 1)
        .chain(items.iter().take(position).rev())
        .find(|item| !item.disabled)
        .map(|item| item.key.clone())
}
