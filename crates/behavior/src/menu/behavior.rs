//! 菜单行为定义：根开合、层级导航、子菜单、typeahead 与可勾选项。

use zenui_runtime::RovingMemory;
use zenui_view::Key;

use crate::kernel::{Behavior, ChangeReason, Command, Transition};
use crate::roving::{
    RovingAxis, RovingBehavior, RovingConfig, RovingEvent, RovingItem, RovingState,
};

use super::state::{item_at, item_at_mut, items_at_level, items_at_level_mut};
use super::{MenuConfig, MenuEvent, MenuItem, MenuItemKind, MenuOwnership, MenuState, RadioGroup};

type MenuTransition<T> = Transition<MenuState<T>, Command<T>, MenuEvent<T>>;

/// 菜单行为。
///
/// 定义持有配置、根 overlay 目标、可选的焦点还原 trigger 与初始项树；
/// 实例状态由 [`BehaviorHost`](crate::kernel::BehaviorHost) 持有。每层导航
/// 组合一个垂直 [`RovingBehavior`](crate::roving::RovingBehavior) 状态，
/// 因此上下移动、Home/End、循环、禁用跳过与 typeahead 累积沿用 roving 的
/// 规则；菜单自身只处理层级开合、左右方向、激活、复选/单选与关闭顺序。
///
/// 命令按状态边沿产生：移动与 typeahead 产生
/// [`Command::Focus`](crate::kernel::Command::Focus)，打开根菜单/子菜单产生
/// `Open` 与首个可聚焦项的 `Focus`，关闭按“最深子菜单到根”的顺序产生
/// `Close`，`focus_return` 开启时再产生还焦点的 `Focus`（根还给 trigger，
/// 子菜单还给父项）；激活产生
/// [`Command::Activate`](crate::kernel::Command::Activate)。
pub struct MenuBehavior<T> {
    config: MenuConfig,
    root: T,
    trigger: Option<T>,
    items: Vec<MenuItem<T>>,
}

impl<T> MenuBehavior<T> {
    /// 用根 overlay 目标与初始项树构造行为；初始关闭。
    pub fn new(root: T, items: impl IntoIterator<Item = MenuItem<T>>) -> Self {
        Self {
            config: MenuConfig::new(),
            root,
            trigger: None,
            items: items.into_iter().collect(),
        }
    }

    /// 设置关闭根菜单时的焦点还原目标；不设置时不发还焦点命令。
    #[must_use]
    pub fn trigger(mut self, trigger: T) -> Self {
        self.trigger = Some(trigger);
        self
    }

    /// 替换配置。
    #[must_use]
    pub fn with_config(mut self, config: MenuConfig) -> Self {
        self.config = config;
        self
    }

    /// 行为配置。
    pub const fn config(&self) -> &MenuConfig {
        &self.config
    }
}

impl<T: Clone + 'static> MenuBehavior<T> {
    fn controlled(&self) -> bool {
        self.config.ownership == MenuOwnership::Controlled
    }

    fn roving_config(&self) -> RovingConfig {
        RovingConfig {
            axis: RovingAxis::Vertical,
            direction: self.config.direction,
            wrap: self.config.wrap,
            memory: RovingMemory::Remembered,
            preferred: None,
            typeahead_timeout: self.config.typeahead_timeout,
        }
    }

    fn roving_definition(&self) -> RovingBehavior<T> {
        RovingBehavior::new(self.roving_config(), Vec::new())
    }

    fn roving_items(items: &[MenuItem<T>]) -> Vec<RovingItem<T>> {
        items
            .iter()
            .map(|item| {
                RovingItem::with_disabled(item.target().clone(), item.label(), item.is_disabled())
            })
            .collect()
    }

    /// 新建一层的导航状态并聚焦第一个启用项；返回状态与 `Focus` 命令。
    fn fresh_level(&self, items: &[MenuItem<T>]) -> (RovingState<T>, Vec<Command<T>>) {
        let definition = RovingBehavior::new(self.roving_config(), Self::roving_items(items));
        let initial = definition.initial();
        let transition = definition.transition(&initial, RovingEvent::Key(Key::Home));
        let commands = transition.commands().to_vec();
        let state = transition.next_state().cloned().unwrap_or(initial);
        (state, commands)
    }

    fn navigate(
        &self,
        state: &MenuState<T>,
        event: RovingEvent<T>,
    ) -> (Option<RovingState<T>>, Vec<Command<T>>) {
        let Some(level) = state.levels.last() else {
            return (None, Vec::new());
        };
        let transition = self.roving_definition().transition(level, event);
        let (next, commands, _timers) = transition.into_parts();
        (next, commands)
    }

    fn replace_level(&self, level: &RovingState<T>, items: &[MenuItem<T>]) -> RovingState<T> {
        let transition = self
            .roving_definition()
            .transition(level, RovingEvent::ItemsChanged(Self::roving_items(items)));
        transition
            .next_state()
            .cloned()
            .unwrap_or_else(|| level.clone())
    }

    fn apply_deepest(
        &self,
        state: &MenuState<T>,
        level: Option<RovingState<T>>,
        commands: Vec<Command<T>>,
    ) -> MenuTransition<T> {
        match level {
            Some(level) => {
                let mut next = state.clone();
                if let Some(slot) = next.levels.last_mut() {
                    *slot = level;
                }
                Transition::to(next).with_commands(commands)
            }
            None if commands.is_empty() => Transition::stay(),
            None => Transition::stay().with_commands(commands),
        }
    }

    /// 把最深层的活动项设为 `index`；`Focus` 事件同时清空 typeahead。
    fn focus_level_item(&self, state: &mut MenuState<T>, index: usize) {
        let next = {
            let Some(level) = state.levels.last() else {
                return;
            };
            let transition = self
                .roving_definition()
                .transition(level, RovingEvent::Focus(index));
            transition.next_state().cloned()
        };
        if let (Some(next), Some(slot)) = (next, state.levels.last_mut()) {
            *slot = next;
        }
    }

    fn reset_level_typeahead(&self, state: &mut MenuState<T>) {
        let next = {
            let Some(level) = state.levels.last() else {
                return;
            };
            let transition = self
                .roving_definition()
                .transition(level, RovingEvent::FocusLost);
            transition.next_state().cloned()
        };
        if let (Some(next), Some(slot)) = (next, state.levels.last_mut()) {
            *slot = next;
        }
    }

    fn interactive(&self, state: &MenuState<T>) -> bool {
        state.open
            && match self.config.ownership {
                MenuOwnership::Uncontrolled => true,
                MenuOwnership::Controlled => state.pending_open.is_none(),
            }
    }

    fn open_menu(&self, state: &MenuState<T>, reason: ChangeReason) -> MenuTransition<T> {
        if state.open {
            if self.controlled() && state.pending_open == Some(false) {
                let mut next = state.clone();
                next.pending_open = Some(true);
                return Transition::to(next).with_command(Command::Open {
                    target: state.root.clone(),
                    reason,
                });
            }
            return Transition::stay();
        }
        if self.controlled() {
            if state.pending_open == Some(true) {
                return Transition::stay();
            }
            let mut next = state.clone();
            next.pending_open = Some(true);
            return Transition::to(next).with_command(Command::Open {
                target: state.root.clone(),
                reason,
            });
        }
        let (level, focus_commands) = self.fresh_level(&state.items);
        let mut next = state.clone();
        next.open = true;
        next.pending_open = None;
        next.path.clear();
        next.levels = vec![level];
        let mut commands = vec![Command::Open {
            target: state.root.clone(),
            reason,
        }];
        commands.extend(focus_commands);
        Transition::to(next).with_commands(commands)
    }

    fn close_menu(&self, state: &MenuState<T>, reason: ChangeReason) -> MenuTransition<T> {
        if !state.open {
            if self.controlled() && state.pending_open == Some(true) {
                let mut next = state.clone();
                next.pending_open = None;
                return Transition::to(next).with_command(Command::Close {
                    target: state.root.clone(),
                    reason,
                });
            }
            return Transition::stay();
        }
        if self.controlled() {
            if state.pending_open == Some(false) {
                return Transition::stay();
            }
            let mut next = state.clone();
            next.pending_open = Some(false);
            return Transition::to(next).with_command(Command::Close {
                target: state.root.clone(),
                reason,
            });
        }
        self.commit_close(state, reason)
    }

    fn commit_close(&self, state: &MenuState<T>, reason: ChangeReason) -> MenuTransition<T> {
        // 子菜单不是被这次输入关掉的：它们的父层关了。
        let mut commands: Vec<Command<T>> = self
            .submenu_targets(state)
            .into_iter()
            .map(|target| Command::Close {
                target,
                reason: ChangeReason::ParentClose,
            })
            .collect();
        commands.push(Command::Close {
            target: state.root.clone(),
            reason,
        });
        if self.config.focus_return
            && let Some(trigger) = state.trigger.clone()
        {
            commands.push(Command::Focus(trigger));
        }
        let mut next = state.clone();
        next.open = false;
        next.pending_open = None;
        next.path.clear();
        next.levels.clear();
        Transition::to(next).with_commands(commands)
    }

    /// 已打开子菜单的 overlay 目标，按最深到根排列。
    fn submenu_targets(&self, state: &MenuState<T>) -> Vec<T> {
        let mut targets = Vec::new();
        let mut level: &[MenuItem<T>] = &state.items;
        for index in &state.path {
            let Some(item) = level.get(*index) else {
                break;
            };
            let Some(target) = item.submenu_target() else {
                break;
            };
            targets.push(target.clone());
            let Some(children) = item.submenu_items() else {
                break;
            };
            level = children;
        }
        targets.reverse();
        targets
    }

    fn toggle(&self, state: &MenuState<T>) -> MenuTransition<T> {
        let desired = state.pending_open.unwrap_or(state.open);
        if desired {
            self.close_menu(state, ChangeReason::TriggerPress)
        } else {
            self.open_menu(state, ChangeReason::TriggerPress)
        }
    }

    fn set_open(&self, state: &MenuState<T>, open: bool) -> MenuTransition<T> {
        if open {
            if state.open {
                if state.pending_open.is_some() {
                    let mut next = state.clone();
                    next.pending_open = None;
                    return Transition::to(next);
                }
                return Transition::stay();
            }
            if self.controlled() {
                let (level, focus_commands) = self.fresh_level(&state.items);
                let mut next = state.clone();
                next.open = true;
                next.pending_open = None;
                next.path.clear();
                next.levels = vec![level];
                return Transition::to(next).with_commands(focus_commands);
            }
            return self.open_menu(state, ChangeReason::Imperative);
        }
        if !state.open {
            if state.pending_open.is_some() {
                let mut next = state.clone();
                next.pending_open = None;
                return Transition::to(next);
            }
            return Transition::stay();
        }
        if self.controlled() {
            let mut next = state.clone();
            next.open = false;
            next.pending_open = None;
            next.path.clear();
            next.levels.clear();
            let mut commands = Vec::new();
            if self.config.focus_return
                && let Some(trigger) = state.trigger.clone()
            {
                commands.push(Command::Focus(trigger));
            }
            return Transition::to(next).with_commands(commands);
        }
        self.commit_close(state, ChangeReason::Imperative)
    }

    fn key(&self, state: &MenuState<T>, key: Key) -> MenuTransition<T> {
        if !self.interactive(state) {
            return Transition::stay();
        }
        match key {
            Key::Enter | Key::Space => self.activate_active(state),
            Key::Escape => self.escape(state),
            Key::ArrowRight => {
                if self.config.opens_with_right() {
                    self.open_submenu(state, ChangeReason::TriggerPress)
                } else {
                    self.close_submenu(state, ChangeReason::EscapeKey)
                }
            }
            Key::ArrowLeft => {
                if self.config.opens_with_right() {
                    self.close_submenu(state, ChangeReason::EscapeKey)
                } else {
                    self.open_submenu(state, ChangeReason::TriggerPress)
                }
            }
            _ => {
                let (level, commands) = self.navigate(state, RovingEvent::Key(key));
                self.apply_deepest(state, level, commands)
            }
        }
    }

    fn escape(&self, state: &MenuState<T>) -> MenuTransition<T> {
        if state.path.is_empty() {
            self.close_menu(state, ChangeReason::EscapeKey)
        } else {
            self.close_submenu(state, ChangeReason::EscapeKey)
        }
    }

    fn open_submenu(&self, state: &MenuState<T>, reason: ChangeReason) -> MenuTransition<T> {
        let Some(level) = state.levels.last() else {
            return Transition::stay();
        };
        let Some(index) = level.active() else {
            return Transition::stay();
        };
        self.open_submenu_at(state, index, reason)
    }

    /// 打开当前层第 `index` 项的子菜单并聚焦第一个可聚焦子项。
    fn open_submenu_at(
        &self,
        state: &MenuState<T>,
        index: usize,
        reason: ChangeReason,
    ) -> MenuTransition<T> {
        let Some(current) = items_at_level(&state.items, &state.path) else {
            return Transition::stay();
        };
        let Some(item) = current.get(index) else {
            return Transition::stay();
        };
        if item.is_disabled() {
            return Transition::stay();
        }
        let Some(submenu) = item.submenu_target().cloned() else {
            return Transition::stay();
        };
        let Some(children) = item.submenu_items() else {
            return Transition::stay();
        };
        let children = children.to_vec();
        let mut next = state.clone();
        self.reset_level_typeahead(&mut next);
        next.path.push(index);
        let (child_level, child_commands) = self.fresh_level(&children);
        next.levels.push(child_level);
        let mut commands = vec![Command::Open {
            target: submenu,
            reason,
        }];
        commands.extend(child_commands);
        Transition::to(next).with_commands(commands)
    }

    /// 关闭比 `keep` 更深的子菜单，命令按最深到浅排列。
    ///
    /// 活动项在每层关闭后回到对应的父项；这里只写导航状态，不产生每层的
    /// 还焦点命令——调用方随后只聚焦它真正要聚焦的项。
    fn close_to_depth(
        &self,
        state: &MenuState<T>,
        keep: usize,
        reason: ChangeReason,
    ) -> (MenuState<T>, Vec<Command<T>>) {
        let mut next = state.clone();
        let mut commands = Vec::new();
        while next.path.len() > keep {
            let Some(&parent_index) = next.path.last() else {
                break;
            };
            let parent_path = &next.path[..next.path.len() - 1];
            let target = items_at_level(&next.items, parent_path)
                .and_then(|level| level.get(parent_index))
                .and_then(MenuItem::submenu_target)
                .cloned();
            next.path.pop();
            next.levels.pop();
            if let Some(target) = target {
                commands.push(Command::Close { target, reason });
            }
            self.focus_level_item(&mut next, parent_index);
        }
        (next, commands)
    }

    /// 指针悬停：在完整路径上移动活动项，并按需开合子菜单。
    fn hover(&self, state: &MenuState<T>, path: Vec<usize>) -> MenuTransition<T> {
        if !self.interactive(state) {
            return Transition::stay();
        }
        let Some(item) = item_at(&state.items, &path) else {
            return Transition::stay();
        };
        if item.is_disabled() {
            return Transition::stay();
        }
        let Some(&index) = path.last() else {
            return Transition::stay();
        };
        let item_level = path.len() - 1;
        if item_level > state.depth() {
            // 目标项在仍未打开的子菜单里，指针不可能真正命中它。
            return Transition::stay();
        }
        let target = item.target().clone();
        let is_submenu = item.submenu_target().is_some();
        let parent_of_open_chain = state.path.get(item_level) == Some(&index);
        let mut next = state.clone();
        let mut commands = Vec::new();
        if item_level < state.depth() {
            let keep = if parent_of_open_chain {
                item_level + 1
            } else {
                item_level
            };
            let (truncated, mut closes) =
                self.close_to_depth(&next, keep, ChangeReason::SubmenuSwitch);
            next = truncated;
            commands.append(&mut closes);
            if parent_of_open_chain {
                // 指针回到已打开子菜单的父项：保留该子菜单，不把焦点移进
                // 已悬停的那一层之外。
                self.reset_level_typeahead(&mut next);
                self.focus_level_item(&mut next, index);
                commands.push(Command::Focus(target));
                return Transition::to(next).with_commands(commands);
            }
        }
        self.reset_level_typeahead(&mut next);
        if is_submenu {
            let opened = self.open_submenu_at(&next, index, ChangeReason::TriggerHover);
            let (state, mut open_commands, _timers) = opened.into_parts();
            commands.append(&mut open_commands);
            let next = state.unwrap_or(next);
            return Transition::to(next).with_commands(commands);
        }
        self.focus_level_item(&mut next, index);
        commands.push(Command::Focus(target));
        Transition::to(next).with_commands(commands)
    }

    /// 完整路径激活：先收起目标项下面的子菜单，再按所在层激活。
    fn activate_path(&self, state: &MenuState<T>, path: Vec<usize>) -> MenuTransition<T> {
        if !self.interactive(state) {
            return Transition::stay();
        }
        let Some(item) = item_at(&state.items, &path) else {
            return Transition::stay();
        };
        if item.is_disabled() {
            return Transition::stay();
        }
        let Some(&index) = path.last() else {
            return Transition::stay();
        };
        let item_level = path.len() - 1;
        if item_level > state.depth() {
            return Transition::stay();
        }
        if item_level == state.depth() {
            return self.activate_at(state, index);
        }
        let target = item.target().clone();
        if state.path.get(item_level) == Some(&index) {
            // 父项自身：关闭更深层，聚焦父项，不重复展开已打开的子菜单。
            let (mut next, mut commands) =
                self.close_to_depth(state, item_level + 1, ChangeReason::ItemPress);
            self.focus_level_item(&mut next, index);
            commands.push(Command::Focus(target));
            return Transition::to(next).with_commands(commands);
        }
        let (next, mut closes) = self.close_to_depth(state, item_level, ChangeReason::ItemPress);
        let activated = self.activate_at(&next, index);
        let (state, mut commands, _timers) = activated.into_parts();
        closes.append(&mut commands);
        Transition::to(state.unwrap_or(next)).with_commands(closes)
    }

    /// 关闭一个仍打开的子菜单层及其后代，保持它的父层。
    ///
    /// 只接受当前打开路径的前缀；内容代际变化后旧下标路径不再命中新项。
    fn close_submenu_path(
        &self,
        state: &MenuState<T>,
        path: &[usize],
        reason: ChangeReason,
    ) -> MenuTransition<T> {
        if state.path.len() < path.len()
            || !state.path.starts_with(path)
            || !self.interactive(state)
            || (path.is_empty() && state.path.is_empty())
        {
            return Transition::stay();
        }
        let keep = path.len().saturating_sub(1);
        let (next, commands) = self.close_to_depth(state, keep, reason);
        if commands.is_empty() {
            Transition::stay()
        } else {
            Transition::to(next).with_commands(commands)
        }
    }

    fn close_submenu(&self, state: &MenuState<T>, reason: ChangeReason) -> MenuTransition<T> {
        let Some(&parent_index) = state.path.last() else {
            return Transition::stay();
        };
        let parent_path = &state.path[..state.path.len() - 1];
        let Some(level_items) = items_at_level(&state.items, parent_path) else {
            return Transition::stay();
        };
        let Some(parent_item) = level_items.get(parent_index) else {
            return Transition::stay();
        };
        let Some(submenu) = parent_item.submenu_target().cloned() else {
            return Transition::stay();
        };
        let parent_target = parent_item.target().clone();
        let mut next = state.clone();
        next.path.pop();
        next.levels.pop();
        self.focus_level_item(&mut next, parent_index);
        // 还焦点命令可以交给 popup 的 `FocusRestore::Trigger`；关闭子菜单的
        // 导航记忆仍会回到父项，因此关掉命令不改变之后的键盘位置。
        let mut commands = vec![Command::Close {
            target: submenu,
            reason,
        }];
        if self.config.focus_return {
            commands.push(Command::Focus(parent_target));
        }
        Transition::to(next).with_commands(commands)
    }

    fn activate_active(&self, state: &MenuState<T>) -> MenuTransition<T> {
        let Some(index) = state.active() else {
            return Transition::stay();
        };
        self.activate_at(state, index)
    }

    fn activate_at(&self, state: &MenuState<T>, index: usize) -> MenuTransition<T> {
        if !self.interactive(state) {
            return Transition::stay();
        }
        let Some(current) = items_at_level(&state.items, &state.path) else {
            return Transition::stay();
        };
        let Some(item) = current.get(index) else {
            return Transition::stay();
        };
        if item.is_disabled() {
            return Transition::stay();
        }
        let target = item.target().clone();
        let checkbox = matches!(item.kind(), MenuItemKind::Checkbox);
        let radio_group = match item.kind() {
            MenuItemKind::Radio { group } => Some(*group),
            _ => None,
        };
        if item.submenu_target().is_some() {
            let mut next = state.clone();
            self.focus_level_item(&mut next, index);
            return self.open_submenu(&next, ChangeReason::TriggerPress);
        }
        let mut next = state.clone();
        self.focus_level_item(&mut next, index);
        let mut commands = vec![Command::Activate {
            target,
            reason: ChangeReason::ItemPress,
        }];
        if !self.controlled() {
            if checkbox {
                toggle_checked_item(&mut next.items, &state.path, index);
            } else if let Some(group) = radio_group {
                check_radio_item(&mut next.items, &state.path, index, group);
            }
        }
        if self.config.close_on_activate {
            if self.controlled() {
                if next.pending_open != Some(false) {
                    next.pending_open = Some(false);
                    commands.push(Command::Close {
                        target: next.root.clone(),
                        reason: ChangeReason::ItemPress,
                    });
                }
            } else {
                let closed = self.commit_close(&next, ChangeReason::ItemPress);
                let (closed_state, mut close_commands, _timers) = closed.into_parts();
                commands.append(&mut close_commands);
                return Transition::to(closed_state.expect("close produces a state"))
                    .with_commands(commands);
            }
        }
        Transition::to(next).with_commands(commands)
    }

    fn text(
        &self,
        state: &MenuState<T>,
        text: String,
        now: std::time::Duration,
    ) -> MenuTransition<T> {
        if !self.interactive(state) {
            return Transition::stay();
        }
        let (level, commands) = self.navigate(state, RovingEvent::Text { text, now });
        self.apply_deepest(state, level, commands)
    }

    fn focus_lost(&self, state: &MenuState<T>) -> MenuTransition<T> {
        if !state.open {
            return Transition::stay();
        }
        let (level, commands) = self.navigate(state, RovingEvent::FocusLost);
        self.apply_deepest(state, level, commands)
    }

    fn set_checked(
        &self,
        state: &MenuState<T>,
        path: Vec<usize>,
        checked: bool,
    ) -> MenuTransition<T> {
        if !state.open {
            return Transition::stay();
        }
        let Some(item) = item_at(&state.items, &path) else {
            return Transition::stay();
        };
        let group = match item.kind() {
            MenuItemKind::Checkbox => None,
            MenuItemKind::Radio { group } => Some(*group),
            _ => return Transition::stay(),
        };
        let mut next = state.clone();
        let mut changed = false;
        if let Some(target) = item_at_mut(&mut next.items, &path)
            && target.is_checked() != checked
        {
            target.set_checked_value(checked);
            changed = true;
        }
        if let (Some(group), true) = (group, checked) {
            let index = *path.last().expect("item path is non-empty");
            let level_path = &path[..path.len() - 1];
            if let Some(level) = items_at_level_mut(&mut next.items, level_path) {
                for (other, sibling) in level.iter_mut().enumerate() {
                    if other == index || !sibling.is_checked() {
                        continue;
                    }
                    if matches!(
                        sibling.kind(),
                        MenuItemKind::Radio { group: sibling_group } if *sibling_group == group
                    ) {
                        sibling.set_checked_value(false);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            Transition::to(next)
        } else {
            Transition::stay()
        }
    }

    fn items_changed(&self, state: &MenuState<T>, items: Vec<MenuItem<T>>) -> MenuTransition<T> {
        let old_items = state.items.clone();
        let old_path = state.path.clone();
        let mut next = state.clone();
        next.items = items;
        let mut path = old_path.clone();
        while !path.is_empty() && items_at_level(&next.items, &path).is_none() {
            path.pop();
        }
        let mut commands = Vec::new();
        for depth in (path.len()..old_path.len()).rev() {
            if let Some(item) = item_at(&old_items, &old_path[..=depth])
                && let Some(target) = item.submenu_target()
            {
                commands.push(Command::Close {
                    target: target.clone(),
                    reason: ChangeReason::Imperative,
                });
            }
        }
        if state.open {
            let mut levels = Vec::new();
            for depth in 0..=path.len() {
                let level_items = items_at_level(&next.items, &path[..depth]).unwrap_or(&[]);
                let level = match state.levels.get(depth) {
                    Some(existing) => self.replace_level(existing, level_items),
                    None => self.fresh_level(level_items).0,
                };
                levels.push(level);
            }
            next.levels = levels;
        } else {
            next.levels.clear();
        }
        next.path = path;
        Transition::to(next).with_commands(commands)
    }
}

impl<T: Clone + 'static> Behavior for MenuBehavior<T> {
    type State = MenuState<T>;
    type Event = MenuEvent<T>;
    type Command = Command<T>;

    fn initial(&self) -> Self::State {
        let mut state = MenuState {
            root: self.root.clone(),
            trigger: self.trigger.clone(),
            items: self.items.clone(),
            open: false,
            path: Vec::new(),
            levels: Vec::new(),
            pending_open: None,
        };
        if self.config.initially_open {
            let (level, _commands) = self.fresh_level(&state.items);
            state.open = true;
            state.levels = vec![level];
        }
        state
    }

    fn transition(&self, state: &Self::State, event: Self::Event) -> MenuTransition<T> {
        match event {
            MenuEvent::Open => self.open_menu(state, ChangeReason::TriggerPress),
            MenuEvent::Close { reason } => self.close_menu(state, reason),
            MenuEvent::Toggle => self.toggle(state),
            MenuEvent::Key(key) => self.key(state, key),
            MenuEvent::Text { text, now } => self.text(state, text, now),
            MenuEvent::Activate(index) => self.activate_at(state, index),
            MenuEvent::Hover { path } => self.hover(state, path),
            MenuEvent::ActivatePath { path } => self.activate_path(state, path),
            MenuEvent::FocusLost => self.focus_lost(state),
            MenuEvent::CloseSubmenuPath { path, reason } => {
                self.close_submenu_path(state, &path, reason)
            }
            MenuEvent::SetOpen(open) => self.set_open(state, open),
            MenuEvent::SetChecked { path, checked } => self.set_checked(state, path, checked),
            MenuEvent::ItemsChanged(items) => self.items_changed(state, items),
        }
    }
}

fn toggle_checked_item<T>(items: &mut Vec<MenuItem<T>>, level_path: &[usize], index: usize) {
    let mut path = level_path.to_vec();
    path.push(index);
    if let Some(item) = item_at_mut(items, &path) {
        let checked = !item.is_checked();
        item.set_checked_value(checked);
    }
}

fn check_radio_item<T>(
    items: &mut Vec<MenuItem<T>>,
    level_path: &[usize],
    index: usize,
    group: RadioGroup,
) {
    let Some(level) = items_at_level_mut(items, level_path) else {
        return;
    };
    for (other, item) in level.iter_mut().enumerate() {
        if matches!(
            item.kind(),
            MenuItemKind::Radio { group: sibling } if *sibling == group
        ) {
            item.set_checked_value(other == index);
        }
    }
}
