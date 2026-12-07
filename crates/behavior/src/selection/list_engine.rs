//! 共享列表引擎（[`ListEngine`]）：把 items、稳定键、已知标签缓存、查询过滤、
//! 排序打分、高亮移动、注入时钟 typeahead 与 [`SelectionModel`] 收敛到一处。
//!
//! 面向扁平与分组列表原语（`Listbox`、`Select`、`Combobox`、`Autocomplete`、
//! `CommandPalette`）：
//! - 以稳定键管理列表项与选择状态；
//! - `known_labels` 缓存所有曾见过的项标签，即使项因异步分页或过滤暂时离开列表，
//!   已选值仍能读回其显示标签；
//! - 内置 `Contains` / `StartsWith` / `None` 三种过滤策略、关键词匹配、可选相关度
//!   打分排序与 `pinned` 永不过滤项（例如“新建条目”动作）；
//! - 组合 [`SelectionModel`]、[`move_index`](crate::roving::move_index) 与
//!   [`Typeahead`](zenui_runtime::Typeahead)，在跳过禁用项与外部 `blocked` 项的前提下
//!   提供统一的高亮导航、typeahead 与选择过渡。
//!
//! 多层级联子菜单（`Menu`）、层级折叠树（`Tree`）与窗口化二维数据网格
//! （`Table`/`DataGrid`）保持各自的专用结构与数据源，只按需复用 [`SelectionModel`]
//! 与 [`roving::collection`](crate::roving::collection)，不强行塞进扁平列表引擎。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::hash::Hash;
use std::time::Duration;

use zenui_runtime::{Typeahead, TypeaheadItem};

use crate::roving::{CollectionStep, move_index};

use super::{
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionOutcome,
    SelectionOwnership, SelectionUpdate,
};

/// 共享列表引擎的一条数据项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListEngineItem<K> {
    /// 稳定项键。
    pub key: K,
    /// 显示文本，参与过滤与 typeahead 匹配，并在离开列表后留在已知标签缓存中。
    pub label: String,
    /// 参与查询过滤的额外关键词（如别名、分组标签）。
    pub keywords: Vec<String>,
    /// 禁用标记；键盘移动、typeahead 与选择默认跳过。
    pub disabled: bool,
    /// 固定标记；`true` 时不受查询过滤隐藏（如“创建新项”入口）。
    pub pinned: bool,
}

impl<K> ListEngineItem<K> {
    /// 构造一个启用、非固定、无额外关键词的列表项。
    pub fn new(key: K, label: impl Into<String>) -> Self {
        Self {
            key,
            label: label.into(),
            keywords: Vec::new(),
            disabled: false,
            pinned: false,
        }
    }

    /// 附加过滤关键词。
    #[must_use]
    pub fn keywords(mut self, keywords: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    /// 设置禁用标记。
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置固定标记（查询过滤时永不隐藏）。
    #[must_use]
    pub const fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }
}

/// 列表查询过滤策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ListFilterMode {
    /// 不按查询过滤（适用于无输入的 Listbox/Select）。
    #[default]
    None,
    /// 忽略大小写子串匹配标签或关键词。
    Contains,
    /// 忽略大小写前缀匹配标签或关键词。
    StartsWith,
}

/// [`ListEngine`] 的构造配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListEngineConfig {
    /// 单选或多选。
    pub mode: SelectionMode,
    /// 非受控提交或受控提案。
    pub ownership: SelectionOwnership,
    /// 高亮移动到首尾时是否循环。
    pub loop_navigation: bool,
    /// 高亮移动与 typeahead 是否跳过禁用项。
    pub skip_disabled: bool,
    /// 查询过滤模式。
    pub filter: ListFilterMode,
    /// 非空查询时是否按匹配度（完全匹配 > 前缀匹配 > 子串匹配 > 关键词匹配）排序。
    pub rank_matches: bool,
    /// typeahead 累积超时时长，默认 500 ms。
    pub typeahead_timeout: Duration,
}

impl Default for ListEngineConfig {
    fn default() -> Self {
        Self {
            mode: SelectionMode::Single,
            ownership: SelectionOwnership::Uncontrolled,
            loop_navigation: false,
            skip_disabled: true,
            filter: ListFilterMode::None,
            rank_matches: false,
            typeahead_timeout: Duration::from_millis(500),
        }
    }
}

impl ListEngineConfig {
    /// 设定单选/多选模式。
    #[must_use]
    pub const fn mode(mut self, mode: SelectionMode) -> Self {
        self.mode = mode;
        self
    }

    /// 设定受控/非受控所有权。
    #[must_use]
    pub const fn ownership(mut self, ownership: SelectionOwnership) -> Self {
        self.ownership = ownership;
        self
    }

    /// 设定导航边界是否循环。
    #[must_use]
    pub const fn loop_navigation(mut self, loop_navigation: bool) -> Self {
        self.loop_navigation = loop_navigation;
        self
    }

    /// 设定导航与 typeahead 是否跳过禁用项。
    #[must_use]
    pub const fn skip_disabled(mut self, skip_disabled: bool) -> Self {
        self.skip_disabled = skip_disabled;
        self
    }

    /// 设定查询过滤模式。
    #[must_use]
    pub const fn filter(mut self, filter: ListFilterMode) -> Self {
        self.filter = filter;
        self
    }

    /// 设定是否按匹配度排序。
    #[must_use]
    pub const fn rank_matches(mut self, rank_matches: bool) -> Self {
        self.rank_matches = rank_matches;
        self
    }

    /// 设定 typeahead 累积超时。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }
}

type BlockedPredicate<K> = Box<dyn Fn(&K) -> bool>;

/// 扁平与分组列表原语共享的状态引擎。
pub struct ListEngine<K> {
    config: ListEngineConfig,
    items: Vec<ListEngineItem<K>>,
    visible_indices: Vec<usize>,
    known_labels: HashMap<K, String>,
    query: String,
    selection: SelectionModel<K>,
    typeahead: Typeahead,
    blocked: Option<BlockedPredicate<K>>,
}

impl<K: fmt::Debug> fmt::Debug for ListEngine<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListEngine")
            .field("config", &self.config)
            .field("items", &self.items.len())
            .field("visible", &self.visible_indices.len())
            .field("query", &self.query)
            .field("known_labels", &self.known_labels.len())
            .finish()
    }
}

impl<K: Clone + Eq + Hash> ListEngine<K> {
    /// 用配置与初始项构造共享列表引擎；重复键保留首次出现。
    pub fn new(
        config: ListEngineConfig,
        items: impl IntoIterator<Item = ListEngineItem<K>>,
    ) -> Self {
        let mut engine = Self {
            selection: SelectionModel::with_ownership(config.mode, config.ownership),
            typeahead: Typeahead::new(config.typeahead_timeout),
            config,
            items: Vec::new(),
            visible_indices: Vec::new(),
            known_labels: HashMap::new(),
            query: String::new(),
            blocked: None,
        };
        engine.set_items(items);
        engine
    }

    /// 安装外部阻塞谓词（例如多选数量达到上限时阻止选择未选项）。
    pub fn set_blocked(&mut self, predicate: impl Fn(&K) -> bool + 'static) {
        self.blocked = Some(Box::new(predicate));
    }

    /// 移除外部阻塞谓词。
    pub fn clear_blocked(&mut self) {
        self.blocked = None;
    }

    /// 当前引擎配置。
    pub const fn config(&self) -> ListEngineConfig {
        self.config
    }

    /// 替换完整项列表，记录全部已知标签并重新计算可见视图，同时保留已有选择值。
    pub fn set_items(&mut self, items: impl IntoIterator<Item = ListEngineItem<K>>) {
        let mut seen = HashSet::new();
        let mut deduped = Vec::new();
        for item in items {
            if seen.insert(item.key.clone()) {
                self.known_labels
                    .insert(item.key.clone(), item.label.clone());
                deduped.push(item);
            }
        }
        self.items = deduped;
        self.recompute_visible();
    }

    /// 更新过滤查询并重算可见视图，不清除已有选择或已知标签缓存。
    pub fn set_query(&mut self, query: impl Into<String>) {
        let next = query.into();
        if self.query == next {
            return;
        }
        self.query = next;
        self.typeahead.reset();
        self.recompute_visible();
    }

    /// 当前过滤查询文本。
    pub fn query(&self) -> &str {
        &self.query
    }

    /// 当前所有可见项（已应用查询过滤、固定项保留与可选相关度排序）。
    pub fn visible_items(&self) -> Vec<&ListEngineItem<K>> {
        self.visible_indices
            .iter()
            .map(|&idx| &self.items[idx])
            .collect()
    }

    /// 可见项数量。
    pub fn visible_len(&self) -> usize {
        self.visible_indices.len()
    }

    /// 查询某键最后一次记录的显示标签；即使该项已被过滤隐藏或换页卸载仍可查到。
    pub fn known_label(&self, key: &K) -> Option<&str> {
        self.known_labels.get(key).map(String::as_str)
    }

    /// 已提交选择值。
    pub fn selected(&self) -> &[K] {
        self.selection.selected()
    }

    /// 当前高亮/活动键。
    pub fn active(&self) -> Option<&K> {
        self.selection.active()
    }

    /// 当前范围选择锚点键。
    pub fn anchor(&self) -> Option<&K> {
        self.selection.anchor()
    }

    /// 当前不在可见列表中的已选键。
    pub fn stale_selected(&self) -> Vec<K> {
        self.selection.stale_selected()
    }

    /// 指定键是否为当前可见列表的最后一项（供无限加载/分页触发使用）。
    pub fn is_last_visible(&self, key: &K) -> bool {
        self.visible_indices
            .last()
            .is_some_and(|&idx| &self.items[idx].key == key)
    }

    /// 借用底层选择模型做只读查询。
    pub const fn selection(&self) -> &SelectionModel<K> {
        &self.selection
    }

    /// 显式设置高亮键；禁用项（在 `skip_disabled` 下）、外部阻塞项或不可见键返回 `false`。
    pub fn set_active(&mut self, key: &K) -> bool {
        let Some(item) = self.find_visible(key) else {
            return false;
        };
        if !self.is_navigable(item) {
            return false;
        }
        let update = self.selection.apply(SelectionEvent::SetActive(key.clone()));
        matches!(
            update.outcome(),
            SelectionOutcome::Applied | SelectionOutcome::Unchanged
        )
    }

    /// 按集合步进移动高亮键，自动跳过禁用项与外部阻塞项；移动成功时返回新的高亮键。
    pub fn move_active(&mut self, step: CollectionStep) -> Option<&K> {
        self.typeahead.reset();
        let navigable: Vec<usize> = self
            .visible_indices
            .iter()
            .copied()
            .filter(|&idx| self.is_navigable(&self.items[idx]))
            .collect();
        if navigable.is_empty() {
            return None;
        }
        let target_item_idx = match step {
            CollectionStep::First => navigable[0],
            CollectionStep::Last => *navigable.last().expect("non-empty navigable"),
            CollectionStep::Delta(delta) => {
                let current_pos = self.selection.active().and_then(|active| {
                    navigable
                        .iter()
                        .position(|&idx| &self.items[idx].key == active)
                });
                let next_pos = match current_pos {
                    Some(pos) => move_index(
                        pos,
                        CollectionStep::Delta(delta),
                        navigable.len(),
                        self.config.loop_navigation,
                    )?,
                    None => {
                        if delta >= 0 {
                            0
                        } else {
                            navigable.len() - 1
                        }
                    }
                };
                navigable[next_pos]
            }
        };
        let target_key = self.items[target_item_idx].key.clone();
        let _ = self.selection.apply(SelectionEvent::SetActive(target_key));
        self.selection.active()
    }

    /// 在注入时钟读数 `now` 下执行 typeahead 字符查找并把高亮移到匹配项。
    pub fn typeahead(&mut self, text: &str, now: Duration) -> Option<&K> {
        if text.is_empty() || text.chars().any(char::is_control) {
            return None;
        }
        let current_visible_pos = self.selection.active().and_then(|active| {
            self.visible_indices
                .iter()
                .position(|&idx| &self.items[idx].key == active)
        });
        let skip_disabled = self.config.skip_disabled;
        let blocked = self.blocked.as_deref();
        let candidates: Vec<TypeaheadItem<'_>> = self
            .visible_indices
            .iter()
            .map(|&idx| {
                let item = &self.items[idx];
                let navigable =
                    (!skip_disabled || !item.disabled) && !blocked.is_some_and(|p| p(&item.key));
                TypeaheadItem::new(&item.label, navigable)
            })
            .collect();
        let matched_pos = self
            .typeahead
            .select(text, now, &candidates, current_visible_pos)?;
        let matched_key = self.items[self.visible_indices[matched_pos]].key.clone();
        let _ = self.selection.apply(SelectionEvent::SetActive(matched_key));
        self.selection.active()
    }

    /// 清空 typeahead 累积缓冲。
    pub fn clear_typeahead(&mut self) {
        self.typeahead.reset();
    }

    /// 对底层 [`SelectionModel`] 应用一次选择事件；若目标项被外部 `blocked` 谓词拦截
    /// 且当前尚未被选中，则返回 `Ignored`。
    pub fn apply_selection(&mut self, event: SelectionEvent<K>) -> SelectionUpdate<K> {
        if let Some(target_key) = selection_target_key(&event)
            && self.is_blocked_key(target_key)
            && !self.selection.is_selected(target_key)
        {
            return SelectionUpdate::new(
                self.selection.selected().to_vec(),
                SelectionOutcome::Ignored,
                false,
            );
        }
        self.selection.apply(event)
    }

    /// 受控模式下由父级同步最终选择值。
    pub fn sync_selected(&mut self, selected: impl IntoIterator<Item = K>) -> SelectionUpdate<K> {
        self.selection.set_selected(selected)
    }

    fn find_visible(&self, key: &K) -> Option<&ListEngineItem<K>> {
        self.visible_indices
            .iter()
            .map(|&idx| &self.items[idx])
            .find(|item| &item.key == key)
    }

    fn is_blocked_key(&self, key: &K) -> bool {
        self.blocked
            .as_ref()
            .is_some_and(|predicate| predicate(key))
    }

    fn is_navigable(&self, item: &ListEngineItem<K>) -> bool {
        if self.config.skip_disabled && item.disabled {
            return false;
        }
        !self.is_blocked_key(&item.key)
    }

    fn recompute_visible(&mut self) {
        let query = self.query.trim().to_lowercase();
        let mut matched: Vec<(u8, usize)> = Vec::with_capacity(self.items.len());
        for (idx, item) in self.items.iter().enumerate() {
            if item.pinned || query.is_empty() || self.config.filter == ListFilterMode::None {
                matched.push((0, idx));
                continue;
            }
            if let Some(score) = match_score(item, &query, self.config.filter) {
                matched.push((score, idx));
            }
        }
        if self.config.rank_matches
            && !query.is_empty()
            && self.config.filter != ListFilterMode::None
        {
            // 按分值降序稳定排序；固定项排在匹配结果之后（或保持稳定顺序）。
            matched.sort_by(|(score_a, idx_a), (score_b, idx_b)| {
                let pin_a = self.items[*idx_a].pinned;
                let pin_b = self.items[*idx_b].pinned;
                pin_a
                    .cmp(&pin_b)
                    .then_with(|| score_b.cmp(score_a))
                    .then_with(|| idx_a.cmp(idx_b))
            });
        }
        self.visible_indices = matched.into_iter().map(|(_, idx)| idx).collect();
        let selection_items: Vec<SelectionItem<K>> = self
            .visible_indices
            .iter()
            .map(|&idx| {
                let item = &self.items[idx];
                if item.disabled {
                    SelectionItem::disabled(item.key.clone())
                } else {
                    SelectionItem::new(item.key.clone())
                }
            })
            .collect();
        self.selection.set_items(selection_items);
    }
}

fn selection_target_key<K>(event: &SelectionEvent<K>) -> Option<&K> {
    match event {
        SelectionEvent::Replace(k)
        | SelectionEvent::Toggle(k)
        | SelectionEvent::Extend { key: k, .. }
        | SelectionEvent::SetActive(k)
        | SelectionEvent::Pointer { key: k, .. }
        | SelectionEvent::Keyboard { key: k, .. } => Some(k),
        SelectionEvent::SelectAll | SelectionEvent::Clear | SelectionEvent::MoveActive { .. } => {
            None
        }
    }
}

/// 计算单条项对小写查询的匹配分值；不匹配返回 `None`。
///
/// 分值越大越靠前：标签完全匹配（4）> 标签前缀匹配（3）> 标签子串匹配（2）> 关键词匹配（1）。
fn match_score<K>(item: &ListEngineItem<K>, query_lower: &str, mode: ListFilterMode) -> Option<u8> {
    let label = item.label.to_lowercase();
    match mode {
        ListFilterMode::None => Some(1),
        ListFilterMode::StartsWith => {
            if label == query_lower {
                Some(4)
            } else if label.starts_with(query_lower) {
                Some(3)
            } else if item
                .keywords
                .iter()
                .any(|kw| kw.to_lowercase().starts_with(query_lower))
            {
                Some(1)
            } else {
                None
            }
        }
        ListFilterMode::Contains => {
            if label == query_lower {
                Some(4)
            } else if label.starts_with(query_lower) {
                Some(3)
            } else if label.contains(query_lower) {
                Some(2)
            } else if item
                .keywords
                .iter()
                .any(|kw| kw.to_lowercase().contains(query_lower))
            {
                Some(1)
            } else {
                None
            }
        }
    }
}
