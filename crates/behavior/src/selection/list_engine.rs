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
//!   [`Typeahead`](zenui_runtime::Typeahead)，在按配置跳过禁用项的前提下提供统一的
//!   高亮导航与 typeahead，并对外部 `blocked` 项仅拦截新增选择（保留高亮与取消选择）。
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
    SelectionEvent, SelectionItem, SelectionMode, SelectionModel, SelectionMove, SelectionOutcome,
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
    ///
    /// 默认 `false`（匹配项保持原始顺序，与 UI SDK 默认布尔过滤一致）；设为 `true`
    /// 时启用 ZenUI 扩展的四级相关度排序。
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
    /// 与 `items` 一一对应的预小写标签与关键词缓存，消除按键过滤时的逐项 `to_lowercase()` 分配。
    lower_cache: Vec<(String, Vec<String>)>,
    visible_indices: Vec<usize>,
    visible_by_key: HashMap<K, usize>,
    known_labels: HashMap<K, String>,
    query: String,
    /// 当前高亮/活动键，独立保存以支持 `skip_disabled(false)` 停留在禁用项上。
    active: Option<K>,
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
            lower_cache: Vec::new(),
            visible_indices: Vec::new(),
            visible_by_key: HashMap::new(),
            known_labels: HashMap::new(),
            query: String::new(),
            active: None,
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
        let mut lower_cache = Vec::new();
        for item in items {
            if seen.insert(item.key.clone()) {
                self.known_labels
                    .insert(item.key.clone(), item.label.clone());
                let lower_label = item.label.to_lowercase();
                let lower_keywords = item.keywords.iter().map(|kw| kw.to_lowercase()).collect();
                lower_cache.push((lower_label, lower_keywords));
                deduped.push(item);
            }
        }
        self.items = deduped;
        self.lower_cache = lower_cache;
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
        self.active.as_ref()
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
    ///
    /// 在 `skip_disabled(true)` 下跳过末尾不可达的禁用项，与 UI SDK `onLastReached` 一致。
    pub fn is_last_visible(&self, key: &K) -> bool {
        self.visible_indices
            .iter()
            .rev()
            .copied()
            .find(|&idx| self.is_navigable(&self.items[idx]))
            .is_some_and(|idx| &self.items[idx].key == key)
    }

    /// 借用底层选择模型做只读查询。
    pub const fn selection(&self) -> &SelectionModel<K> {
        &self.selection
    }

    /// 克隆底层选择模型供组件适配层做可取消预览。
    pub fn clone_selection(&self) -> SelectionModel<K> {
        self.selection.clone()
    }

    /// 用已通过取消检查的选择模型替换底层选择状态并同步活动键。
    pub fn commit_selection(&mut self, selection: SelectionModel<K>) {
        self.selection = selection;
        if let Some(active) = self.selection.active() {
            self.active = Some(active.clone());
        } else if self.active.as_ref().is_some_and(|key| {
            self.find_visible(key)
                .is_none_or(|item| !self.is_navigable(item))
        }) {
            self.active = None;
        }
    }

    /// 显式设置高亮键；不可见或在 `skip_disabled(true)` 下被禁用的键返回 `false`。
    ///
    /// 外部 `blocked` 项仍保持键盘可达，只拦截选择变更，不阻止高亮落焦。
    pub fn set_active(&mut self, key: &K) -> bool {
        let Some(disabled) = self
            .find_visible(key)
            .filter(|item| self.is_navigable(item))
            .map(|item| item.disabled)
        else {
            return false;
        };
        self.active = Some(key.clone());
        if !disabled {
            let _ = self.selection.apply(SelectionEvent::SetActive(key.clone()));
        }
        true
    }

    /// 清除当前高亮键，保留选择与锚点。
    pub fn clear_active(&mut self) {
        self.active = None;
        self.selection.clear_active();
    }

    /// 按集合步进移动高亮键；遵循 `skip_disabled`，并保持外部 `blocked` 项可达。
    pub fn move_active(&mut self, step: CollectionStep) -> Option<&K> {
        self.typeahead.reset();
        let target_key = self.resolve_step(step, self.config.loop_navigation)?;
        let _ = self.set_active(&target_key);
        self.active.as_ref()
    }

    /// 在注入时钟读数 `now` 下执行 typeahead 字符查找并把高亮移到匹配项。
    ///
    /// 固定项（`pinned`）不参与 typeahead；外部 `blocked` 项仍可通过 typeahead 高亮。
    pub fn typeahead(&mut self, text: &str, now: Duration) -> Option<&K> {
        if text.is_empty() || text.chars().any(char::is_control) {
            return None;
        }
        let current_visible_pos = self.active.as_ref().and_then(|active| {
            self.visible_indices
                .iter()
                .position(|&idx| &self.items[idx].key == active)
        });
        let skip_disabled = self.config.skip_disabled;
        let candidates: Vec<TypeaheadItem<'_>> = self
            .visible_indices
            .iter()
            .map(|&idx| {
                let item = &self.items[idx];
                let eligible = !item.pinned && (!skip_disabled || !item.disabled);
                TypeaheadItem::new(&item.label, eligible)
            })
            .collect();
        let matched_pos = self
            .typeahead
            .select(text, now, &candidates, current_visible_pos)?;
        let matched_key = self.items[self.visible_indices[matched_pos]].key.clone();
        let _ = self.set_active(&matched_key);
        self.active.as_ref()
    }

    /// 清空 typeahead 累积缓冲。
    pub fn clear_typeahead(&mut self) {
        self.typeahead.reset();
    }

    /// 对底层 [`SelectionModel`] 应用一次选择事件。
    ///
    /// - 外部 `blocked` 谓词会拦截所有未选中被阻塞项的新增选择（含单选、切换、
    ///   范围扩展、Shift 指针/键盘与 `SelectAll`），但仍允许取消已选中的阻塞项；
    /// - 导航类事件（`SetActive`、无选择伴随的 `MoveActive`）保持对阻塞项及
    ///   `skip_disabled(false)` 禁用项的可达性。
    pub fn apply_selection(&mut self, event: SelectionEvent<K>) -> SelectionUpdate<K> {
        match event {
            SelectionEvent::SetActive(key) => {
                let previous = self.active.clone();
                if self.set_active(&key) {
                    let outcome = if previous.as_ref() == Some(&key) {
                        SelectionOutcome::Unchanged
                    } else {
                        SelectionOutcome::Applied
                    };
                    SelectionUpdate::new(self.selection.selected().to_vec(), outcome, false)
                } else {
                    SelectionUpdate::new(
                        self.selection.selected().to_vec(),
                        SelectionOutcome::Ignored,
                        false,
                    )
                }
            }
            SelectionEvent::MoveActive { motion, modifiers } => {
                self.apply_move_active(motion, modifiers)
            }
            other => self.apply_selection_with_blocked_mask(other),
        }
    }

    /// 受控模式下由父级同步最终选择值。
    pub fn sync_selected(&mut self, selected: impl IntoIterator<Item = K>) -> SelectionUpdate<K> {
        let update = self.selection.set_selected(selected);
        if self.active.is_none()
            && let Some(active) = self.selection.active()
        {
            self.active = Some(active.clone());
        }
        update
    }

    fn resolve_step(&self, step: CollectionStep, loop_wrap: bool) -> Option<K> {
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
                let current_pos = self.active.as_ref().and_then(|active| {
                    navigable
                        .iter()
                        .position(|&idx| &self.items[idx].key == active)
                });
                let next_pos = match current_pos {
                    Some(pos) => move_index(
                        pos,
                        CollectionStep::Delta(delta),
                        navigable.len(),
                        loop_wrap,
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
        Some(self.items[target_item_idx].key.clone())
    }

    fn apply_move_active(
        &mut self,
        motion: SelectionMove,
        modifiers: zenui_view::Modifiers,
    ) -> SelectionUpdate<K> {
        let step = match motion {
            SelectionMove::First => CollectionStep::First,
            SelectionMove::Last => CollectionStep::Last,
            SelectionMove::Next => CollectionStep::Delta(1),
            SelectionMove::Previous => CollectionStep::Delta(-1),
        };
        // Shift 范围扩展不首尾循环，避免选区跨越锚点断开。
        let loop_wrap = self.config.loop_navigation && !modifiers.shift();
        let Some(target) = self.resolve_step(step, loop_wrap) else {
            return SelectionUpdate::new(
                self.selection.selected().to_vec(),
                SelectionOutcome::Ignored,
                false,
            );
        };
        let previous_active = self.active.clone();
        let additive = modifiers.control() || modifiers.meta();
        let target_disabled = self.find_visible(&target).is_some_and(|item| item.disabled);
        let target_blocked = self.is_blocked_key(&target) && !self.selection.is_selected(&target);

        if self.config.mode == SelectionMode::Single && !additive {
            if target_disabled || target_blocked {
                let _ = self.set_active(&target);
                let outcome = if previous_active.as_ref() == Some(&target) {
                    SelectionOutcome::Unchanged
                } else {
                    SelectionOutcome::Applied
                };
                return SelectionUpdate::new(self.selection.selected().to_vec(), outcome, false);
            }
            let update =
                self.apply_selection_with_blocked_mask(SelectionEvent::Replace(target.clone()));
            self.active = Some(target.clone());
            if previous_active.as_ref() != Some(&target)
                && update.outcome() == SelectionOutcome::Unchanged
            {
                return SelectionUpdate::new(
                    update.selection().to_vec(),
                    SelectionOutcome::Applied,
                    update.selection_changed(),
                );
            }
            return update;
        }

        if self.config.mode == SelectionMode::Multiple && modifiers.shift() {
            let visible_anchor = self.selection.anchor().cloned().filter(|key| {
                self.visible_indices
                    .iter()
                    .any(|&idx| self.items[idx].key == *key)
            });
            let anchor_key = visible_anchor
                .clone()
                .or(previous_active.clone())
                .unwrap_or_else(|| target.clone());
            if visible_anchor.is_none() {
                self.selection.set_anchor(Some(anchor_key.clone()));
            }
            if !target_disabled && !target_blocked {
                let update = self.apply_selection_with_blocked_mask(SelectionEvent::Extend {
                    key: target.clone(),
                    additive,
                });
                self.active = Some(target.clone());
                if previous_active.as_ref() != Some(&target)
                    && update.outcome() == SelectionOutcome::Unchanged
                {
                    return SelectionUpdate::new(
                        update.selection().to_vec(),
                        SelectionOutcome::Applied,
                        update.selection_changed(),
                    );
                }
                return update;
            }
            // 目标项本身被禁用或阻塞：仍对锚点到目标之间的非禁用非阻塞项执行范围选择。
            let _ = self.set_active(&target);
            let anchor_pos = self
                .visible_indices
                .iter()
                .position(|&idx| self.items[idx].key == anchor_key);
            let target_pos = self
                .visible_indices
                .iter()
                .position(|&idx| self.items[idx].key == target);
            if let (Some(a), Some(t)) = (anchor_pos, target_pos) {
                let (lo, hi) = if a <= t { (a, t) } else { (t, a) };
                let range_keys: Vec<K> = self.visible_indices[lo..=hi]
                    .iter()
                    .map(|&idx| &self.items[idx])
                    .filter(|item| {
                        !item.disabled
                            && (!self.is_blocked_key(&item.key)
                                || self.selection.is_selected(&item.key))
                    })
                    .map(|item| item.key.clone())
                    .collect();
                if !range_keys.is_empty() {
                    let proposal = if additive {
                        let mut seen: HashSet<K> =
                            self.selection.selected().iter().cloned().collect();
                        let mut merged = self.selection.selected().to_vec();
                        for key in range_keys {
                            if seen.insert(key.clone()) {
                                merged.push(key);
                            }
                        }
                        merged
                    } else {
                        range_keys
                    };
                    let changed = proposal.len() != self.selection.selected().len()
                        || !proposal.iter().all(|key| self.selection.is_selected(key));
                    if self.config.ownership.is_controlled() {
                        let outcome = if changed || previous_active.as_ref() != Some(&target) {
                            SelectionOutcome::Applied
                        } else {
                            SelectionOutcome::Unchanged
                        };
                        return SelectionUpdate::new(proposal, outcome, changed);
                    }
                    if changed {
                        return self.selection.set_selected(proposal);
                    }
                }
            }
            let outcome = if previous_active.as_ref() == Some(&target) {
                SelectionOutcome::Unchanged
            } else {
                SelectionOutcome::Applied
            };
            return SelectionUpdate::new(self.selection.selected().to_vec(), outcome, false);
        }

        let _ = self.set_active(&target);
        let outcome = if previous_active.as_ref() == Some(&target) {
            SelectionOutcome::Unchanged
        } else {
            SelectionOutcome::Applied
        };
        SelectionUpdate::new(self.selection.selected().to_vec(), outcome, false)
    }

    fn apply_selection_with_blocked_mask(
        &mut self,
        event: SelectionEvent<K>,
    ) -> SelectionUpdate<K> {
        let preserves_active = matches!(event, SelectionEvent::SelectAll | SelectionEvent::Clear);
        let is_select_all = matches!(event, SelectionEvent::SelectAll);
        let is_extend = match &event {
            SelectionEvent::Extend { .. } => true,
            SelectionEvent::Pointer { modifiers, .. }
            | SelectionEvent::Keyboard { modifiers, .. } => modifiers.shift(),
            _ => false,
        };
        let saved_before_active = self.active.clone();
        let saved_before_anchor = self.selection.anchor().cloned();
        let unanchored_active = (is_extend && saved_before_anchor.is_none())
            .then(|| self.active.clone())
            .flatten()
            .filter(|key| self.find_visible(key).is_some());
        let has_pinned_for_select_all = is_select_all
            && self
                .visible_indices
                .iter()
                .any(|&idx| self.items[idx].pinned);

        if self.blocked.is_none() && !has_pinned_for_select_all {
            if let Some(anchor_key) = unanchored_active {
                self.selection.set_anchor(Some(anchor_key));
            }
            let update = self.selection.apply(event);
            if update.outcome() == SelectionOutcome::Ignored {
                self.selection.set_anchor(saved_before_anchor);
                return update;
            }
            if !preserves_active && let Some(active) = self.selection.active() {
                self.active = Some(active.clone());
            }
            if !preserves_active
                && saved_before_active != self.active
                && update.outcome() == SelectionOutcome::Unchanged
            {
                return SelectionUpdate::new(
                    update.selection().to_vec(),
                    SelectionOutcome::Applied,
                    update.selection_changed(),
                );
            }
            return update;
        }
        // 把“被阻塞且尚未选中”的项（以及 `SelectAll` 下的 `pinned` 固定动作项）临时标为
        // 不可选，使 Replace / Toggle / Extend / SelectAll / Shift 指针与键盘事件全部遵守约束，
        // 同时保留已选中阻塞项的取消选择能力；在克隆上试跑避免 Ignored 路径误改既有 active/anchor。
        let saved_before_selection_active = self.selection.active().cloned();
        let mut trial = self.selection.clone();
        let masked_items: Vec<SelectionItem<K>> = self
            .visible_indices
            .iter()
            .map(|&idx| {
                let item = &self.items[idx];
                let pinned_excluded = is_select_all && item.pinned;
                let unselectable = item.disabled
                    || pinned_excluded
                    || (self.is_blocked_key(&item.key) && !trial.is_selected(&item.key));
                if unselectable {
                    SelectionItem::disabled(item.key.clone())
                } else {
                    SelectionItem::new(item.key.clone())
                }
            })
            .collect();
        trial.set_items(masked_items);
        // `set_items` 在被掩码的 `active` 处会重定位 `trial.active` 并在 `anchor == None` 时
        // 以重定位后的键补齐 `anchor`；这里按试跑前的真实 `anchor`（或无锚点 `Extend` 的真实
        // `self.active`）显式恢复 `trial.anchor`，避免把无关相邻项误选入范围。
        trial.set_anchor(unanchored_active.or_else(|| saved_before_anchor.clone()));
        let update = trial.apply(event);
        if update.outcome() == SelectionOutcome::Ignored {
            return update;
        }
        let saved_trial_active = trial.active().cloned();
        let saved_trial_anchor = trial.anchor().cloned();
        let real_items: Vec<SelectionItem<K>> = self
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
        trial.set_items(real_items);
        if preserves_active {
            match saved_before_selection_active {
                Some(active) => {
                    let _ = trial.set_active(active);
                }
                None => {
                    trial.clear_active();
                }
            }
            trial.set_anchor(saved_before_anchor);
        } else {
            if let Some(active) = saved_trial_active {
                let _ = trial.set_active(active);
            }
            trial.set_anchor(saved_trial_anchor);
        }
        self.selection = trial;
        if preserves_active {
            self.active = saved_before_active;
        } else {
            if let Some(active) = self.selection.active() {
                self.active = Some(active.clone());
            }
            if saved_before_active != self.active && update.outcome() == SelectionOutcome::Unchanged
            {
                return SelectionUpdate::new(
                    update.selection().to_vec(),
                    SelectionOutcome::Applied,
                    update.selection_changed(),
                );
            }
        }
        update
    }

    fn sync_selection_items(&mut self) {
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

    fn find_visible(&self, key: &K) -> Option<&ListEngineItem<K>> {
        self.visible_by_key.get(key).map(|&idx| &self.items[idx])
    }

    fn is_blocked_key(&self, key: &K) -> bool {
        self.blocked
            .as_ref()
            .is_some_and(|predicate| predicate(key))
    }

    fn is_navigable(&self, item: &ListEngineItem<K>) -> bool {
        !(self.config.skip_disabled && item.disabled)
    }

    fn recompute_visible(&mut self) {
        let query = self.query.trim().to_lowercase();
        let mut matched: Vec<(u8, usize)> = Vec::with_capacity(self.items.len());
        for (idx, item) in self.items.iter().enumerate() {
            if item.pinned || query.is_empty() || self.config.filter == ListFilterMode::None {
                matched.push((0, idx));
                continue;
            }
            let (lower_label, lower_keywords) = &self.lower_cache[idx];
            if let Some(score) =
                match_score_cached(lower_label, lower_keywords, &query, self.config.filter)
            {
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
        self.visible_indices.clear();
        self.visible_indices.reserve(matched.len());
        self.visible_by_key.clear();
        self.visible_by_key.reserve(matched.len());
        for (_, idx) in matched {
            self.visible_indices.push(idx);
            self.visible_by_key.insert(self.items[idx].key.clone(), idx);
        }
        self.sync_selection_items();
        let active_still_valid = self.active.as_ref().is_some_and(|key| {
            self.find_visible(key)
                .is_some_and(|item| self.is_navigable(item))
        });
        if !active_still_valid {
            self.active = self.selection.active().cloned();
        }
    }
}

/// 计算单条项对小写查询的匹配分值；直接消费预小写缓存，零临时字符串分配。
///
/// 分值越大越靠前：标签完全匹配（4）> 标签前缀匹配（3）> 标签子串匹配（2）> 关键词匹配（1）。
fn match_score_cached(
    label_lower: &str,
    keywords_lower: &[String],
    query_lower: &str,
    mode: ListFilterMode,
) -> Option<u8> {
    match mode {
        ListFilterMode::None => Some(1),
        ListFilterMode::StartsWith => {
            if label_lower == query_lower {
                Some(4)
            } else if label_lower.starts_with(query_lower) {
                Some(3)
            } else if keywords_lower.iter().any(|kw| kw.starts_with(query_lower)) {
                Some(1)
            } else {
                None
            }
        }
        ListFilterMode::Contains => {
            if label_lower == query_lower {
                Some(4)
            } else if label_lower.starts_with(query_lower) {
                Some(3)
            } else if label_lower.contains(query_lower) {
                Some(2)
            } else if keywords_lower.iter().any(|kw| kw.contains(query_lower)) {
                Some(1)
            } else {
                None
            }
        }
    }
}
