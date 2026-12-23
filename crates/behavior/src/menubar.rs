//! 菜单栏行为：顶层 roving focus、悬停切换已打开菜单与跨菜单键盘导航。
//!
//! 对齐 UI SDK `components/menubar/menubar.ts` 与 WAI-ARIA APG Menubar：
//! - 顶层触发器维护组内唯一 tab stop（首次为首个启用项，随后记忆最近聚焦项；
//!   整个菜单栏禁用时保留首个触发器可聚焦以维持可发现性）；
//! - 已有菜单打开时，指针移过其它启用触发器或按左右/上下方向键直接切换打开
//!   邻近菜单（旧菜单以 `SubmenuSwitch` 关闭，新菜单以 `TriggerPress` 打开）；
//! - 打开中的菜单在无子菜单的菜单项上收到水平方向键时，水平菜单栏切换到相邻菜单，
//!   垂直菜单栏按返回方向请求关闭。

use std::time::Duration;

use zenui_runtime::{Typeahead, TypeaheadItem};
use zenui_view::Key;

use crate::kernel::change::{ChangeDetails, ChangeReason, ChangeSource};
use crate::roving::RovingAxis;
use crate::roving::collection::{
    CollectionStep, RovingCandidate, move_index, roving_stop, step_for,
};

/// 菜单栏排列方向。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MenubarOrientation {
    /// 水平菜单栏（左右切换触发器，上下打开菜单）。
    #[default]
    Horizontal,
    /// 垂直菜单栏（上下切换触发器，行内前进方向打开菜单）。
    Vertical,
}

/// 菜单打开后应把焦点落到哪里。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenubarOpenFocus {
    /// 聚焦第一个启用菜单项。
    First,
    /// 聚焦最后一个启用菜单项。
    Last,
    /// 聚焦菜单容器本身（常用于指针打开）。
    Popup,
}

/// 菜单栏中的一个顶层菜单描述。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenubarItem {
    /// 稳定菜单键。
    pub id: String,
    /// 用于 typeahead 匹配的显示标签。
    pub label: String,
    /// 该菜单触发器是否禁用。
    pub disabled: bool,
}

impl MenubarItem {
    /// 构造一个启用的菜单栏项。
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            disabled: false,
        }
    }

    /// 标记是否禁用。
    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

/// 菜单栏配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenubarConfig {
    /// 排列方向。
    pub orientation: MenubarOrientation,
    /// 方向键是否在首尾循环。
    pub loop_focus: bool,
    /// 整个菜单栏是否禁用。
    pub disabled: bool,
}

impl Default for MenubarConfig {
    fn default() -> Self {
        Self {
            orientation: MenubarOrientation::Horizontal,
            loop_focus: true,
            disabled: false,
        }
    }
}

/// 菜单栏输出的离散动作指令，由适配器落到具体触发器与菜单实例。
#[derive(Clone, Debug)]
pub enum MenubarAction {
    /// 把焦点移到指定触发器。
    FocusTrigger(String),
    /// 打开指定菜单并定位初始焦点。
    OpenMenu {
        /// 目标菜单键。
        id: String,
        /// 打开后焦点去向。
        focus: MenubarOpenFocus,
        /// 变更原因与来源。
        details: ChangeDetails,
    },
    /// 关闭指定菜单。
    CloseMenu {
        /// 目标菜单键。
        id: String,
        /// 是否恢复焦点到触发器。
        restore_focus: bool,
        /// 变更原因与来源。
        details: ChangeDetails,
    },
}

/// 打开中的菜单内按跨菜单方向键的裁决结果。
#[derive(Clone, Debug)]
pub enum MenubarMenuArrowOutcome {
    /// 不属于菜单栏跨菜单导航。
    Ignored,
    /// 垂直菜单栏收到返回方向键：应关闭当前菜单。
    CloseCurrent,
    /// 水平菜单栏已切换到相邻菜单（附带关旧开新动作）。
    Moved(Vec<MenubarAction>),
}

/// 确定性菜单栏状态机。
#[derive(Clone, Debug)]
pub struct MenubarModel {
    config: MenubarConfig,
    items: Vec<MenubarItem>,
    stop: Option<String>,
    open: Option<String>,
    /// 悬停过禁用触发器后仍处于菜单模式，直到 Escape 或失焦退出。
    menu_mode_held: bool,
    typeahead: Typeahead,
}

impl MenubarModel {
    /// 以配置和顶层菜单列表构造状态机。
    pub fn new(config: MenubarConfig, items: Vec<MenubarItem>) -> Self {
        let mut model = Self {
            config,
            items,
            stop: None,
            open: None,
            menu_mode_held: false,
            typeahead: Typeahead::with_default_timeout(),
        };
        model.recompute_stop();
        model
    }

    /// 当前持有 tab stop 的触发器键。
    pub fn tab_stop(&self) -> Option<&str> {
        self.stop.as_deref()
    }

    /// 当前打开的菜单键。
    pub fn open_menu(&self) -> Option<&str> {
        self.open.as_deref()
    }

    /// 是否有菜单处于打开状态。
    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// 更新配置。
    pub fn set_config(&mut self, config: MenubarConfig) {
        self.config = config;
        self.recompute_stop();
    }

    /// 更新顶层菜单项。
    pub fn set_items(&mut self, items: Vec<MenubarItem>) {
        self.items = items;
        if let Some(open_id) = &self.open
            && !self.items.iter().any(|item| &item.id == open_id)
        {
            self.open = None;
        }
        self.recompute_stop();
    }

    /// 同步某菜单的实际开合结果（用于受控或外部关闭）。
    pub fn sync_open(&mut self, id: Option<&str>) {
        self.open = id.map(str::to_owned);
        if let Some(open_id) = &self.open {
            self.menu_mode_held = false;
            self.stop = Some(open_id.clone());
        }
    }

    /// 菜单栏失焦时退出菜单悬停保持模式。
    pub fn blur(&mut self) {
        self.menu_mode_held = false;
    }

    /// 触发器按下：打开或切换关闭对应菜单。
    pub fn trigger_press(&mut self, id: &str, source: ChangeSource) -> Vec<MenubarAction> {
        if self.config.disabled {
            return Vec::new();
        }
        let Some(item) = self.items.iter().find(|item| item.id == id) else {
            return Vec::new();
        };
        if item.disabled {
            return Vec::new();
        }
        self.stop = Some(item.id.clone());
        self.menu_mode_held = false;

        if self.open.as_deref() == Some(id) {
            self.open = None;
            return vec![MenubarAction::CloseMenu {
                id: id.to_owned(),
                restore_focus: true,
                details: ChangeDetails::new(ChangeReason::TriggerPress, source),
            }];
        }

        let mut actions = Vec::new();
        if let Some(prev) = self.open.take() {
            actions.push(MenubarAction::CloseMenu {
                id: prev,
                restore_focus: false,
                details: ChangeDetails::new(ChangeReason::SubmenuSwitch, source),
            });
        }
        self.open = Some(id.to_owned());
        let focus = if source == ChangeSource::Keyboard {
            MenubarOpenFocus::First
        } else {
            MenubarOpenFocus::Popup
        };
        actions.push(MenubarAction::OpenMenu {
            id: id.to_owned(),
            focus,
            details: ChangeDetails::new(ChangeReason::TriggerPress, source),
        });
        actions
    }

    /// 指针移入触发器：已有菜单打开或处于菜单模式时切换打开对应菜单。
    pub fn trigger_pointer_enter(&mut self, id: &str, source: ChangeSource) -> Vec<MenubarAction> {
        if self.config.disabled || (self.open.is_none() && !self.menu_mode_held) {
            return Vec::new();
        }
        if self.open.as_deref() == Some(id) {
            return Vec::new();
        }
        let Some(item) = self.items.iter().find(|item| item.id == id) else {
            return Vec::new();
        };
        if item.disabled {
            let mut actions = Vec::new();
            if let Some(prev) = self.open.take() {
                self.menu_mode_held = true;
                actions.push(MenubarAction::CloseMenu {
                    id: prev,
                    restore_focus: false,
                    details: ChangeDetails::new(ChangeReason::SubmenuSwitch, source),
                });
            }
            return actions;
        }
        self.stop = Some(item.id.clone());
        self.menu_mode_held = false;
        let mut actions = Vec::new();
        if let Some(prev) = self.open.take() {
            actions.push(MenubarAction::CloseMenu {
                id: prev,
                restore_focus: false,
                details: ChangeDetails::new(ChangeReason::SubmenuSwitch, source),
            });
        }
        self.open = Some(item.id.clone());
        actions.push(MenubarAction::OpenMenu {
            id: item.id.clone(),
            focus: MenubarOpenFocus::Popup,
            details: ChangeDetails::new(ChangeReason::TriggerHover, source),
        });
        actions
    }

    /// 触发器收到键盘按键：沿菜单栏方向移动、打开菜单、Escape 关闭或 typeahead。
    pub fn trigger_keydown(
        &mut self,
        current_id: &str,
        key: Key,
        typed_char: Option<&str>,
        rtl: bool,
        now: Duration,
    ) -> Vec<MenubarAction> {
        if key == Key::Escape {
            self.menu_mode_held = false;
            return self.close(ChangeReason::EscapeKey, ChangeSource::Keyboard, true);
        }
        let Some(current_index) = self.items.iter().position(|item| item.id == current_id) else {
            return Vec::new();
        };

        let axis = match self.config.orientation {
            MenubarOrientation::Horizontal => RovingAxis::Horizontal,
            MenubarOrientation::Vertical => RovingAxis::Vertical,
        };
        if let Some(step) = step_for(key, axis, rtl) {
            if let Some(next_index) = self.move_enabled(current_index, step)
                && next_index != current_index
            {
                return self.move_to_index(next_index, self.open.is_some(), ChangeSource::Keyboard);
            }
            return Vec::new();
        }

        // 打开当前触发器的菜单：Enter / Space / 垂直于菜单栏的方向键。
        let open_focus = match (self.config.orientation, key, rtl) {
            (_, Key::Enter | Key::Space, _) => Some(MenubarOpenFocus::First),
            (MenubarOrientation::Horizontal, Key::ArrowDown, _) => Some(MenubarOpenFocus::First),
            (MenubarOrientation::Horizontal, Key::ArrowUp, _) => Some(MenubarOpenFocus::Last),
            (MenubarOrientation::Vertical, Key::ArrowRight, false)
            | (MenubarOrientation::Vertical, Key::ArrowLeft, true) => Some(MenubarOpenFocus::First),
            _ => None,
        };
        if let Some(focus) = open_focus {
            if self.config.disabled || self.items[current_index].disabled {
                return Vec::new();
            }
            self.stop = Some(current_id.to_owned());
            self.menu_mode_held = false;
            let mut actions = Vec::new();
            if let Some(prev) = self.open.take()
                && prev != current_id
            {
                actions.push(MenubarAction::CloseMenu {
                    id: prev,
                    restore_focus: false,
                    details: ChangeDetails::new(
                        ChangeReason::SubmenuSwitch,
                        ChangeSource::Keyboard,
                    ),
                });
            }
            self.open = Some(current_id.to_owned());
            actions.push(MenubarAction::OpenMenu {
                id: current_id.to_owned(),
                focus,
                details: ChangeDetails::new(ChangeReason::TriggerPress, ChangeSource::Keyboard),
            });
            return actions;
        }

        // Typeahead 匹配。
        if let Some(text) = typed_char
            && !text.is_empty()
        {
            let candidates: Vec<TypeaheadItem<'_>> = self
                .items
                .iter()
                .map(|item| {
                    TypeaheadItem::new(&item.label, !self.config.disabled && !item.disabled)
                })
                .collect();
            if let Some(matched) =
                self.typeahead
                    .select(text, now, &candidates, Some(current_index))
                && matched != current_index
            {
                return self.move_to_index(matched, self.open.is_some(), ChangeSource::Keyboard);
            }
        }

        Vec::new()
    }

    /// 打开中的菜单内（当前项无子菜单时）收到左右方向键。
    pub fn menu_arrow(&mut self, open_id: &str, forward: bool) -> MenubarMenuArrowOutcome {
        if self.config.orientation == MenubarOrientation::Vertical {
            return if !forward {
                MenubarMenuArrowOutcome::CloseCurrent
            } else {
                MenubarMenuArrowOutcome::Ignored
            };
        }
        let Some(index) = self.items.iter().position(|item| item.id == open_id) else {
            return MenubarMenuArrowOutcome::Ignored;
        };
        let step = CollectionStep::Delta(if forward { 1 } else { -1 });
        let Some(next_index) = self.move_enabled(index, step) else {
            return MenubarMenuArrowOutcome::Moved(Vec::new());
        };
        if next_index == index {
            return MenubarMenuArrowOutcome::Moved(Vec::new());
        }
        MenubarMenuArrowOutcome::Moved(self.move_to_index(next_index, true, ChangeSource::Keyboard))
    }

    /// 关闭当前打开的菜单。
    pub fn close(
        &mut self,
        reason: ChangeReason,
        source: ChangeSource,
        restore_focus: bool,
    ) -> Vec<MenubarAction> {
        let Some(open_id) = self.open.take() else {
            return Vec::new();
        };
        vec![MenubarAction::CloseMenu {
            id: open_id,
            restore_focus,
            details: ChangeDetails::new(reason, source),
        }]
    }

    fn move_enabled(&self, from: usize, step: CollectionStep) -> Option<usize> {
        let count = self.items.len();
        if count == 0 {
            return None;
        }
        if self.config.disabled {
            return move_index(from, step, count, self.config.loop_focus);
        }
        match step {
            CollectionStep::First => self.items.iter().position(|item| !item.disabled),
            CollectionStep::Last => self.items.iter().rposition(|item| !item.disabled),
            CollectionStep::Delta(delta) => {
                let dir = if delta >= 0 { 1 } else { -1 };
                let mut cursor = from;
                for _ in 0..count {
                    let next = move_index(
                        cursor,
                        CollectionStep::Delta(dir),
                        count,
                        self.config.loop_focus,
                    )?;
                    if next == cursor {
                        return None;
                    }
                    if !self.items[next].disabled {
                        return Some(next);
                    }
                    cursor = next;
                }
                None
            }
        }
    }

    fn move_to_index(
        &mut self,
        index: usize,
        open_next: bool,
        source: ChangeSource,
    ) -> Vec<MenubarAction> {
        let target = &self.items[index];
        let target_id = target.id.clone();
        let target_disabled = self.config.disabled || target.disabled;
        self.stop = Some(target_id.clone());

        let mut actions = Vec::new();
        if let Some(prev) = self.open.take()
            && prev != target_id
        {
            actions.push(MenubarAction::CloseMenu {
                id: prev,
                restore_focus: false,
                details: ChangeDetails::new(ChangeReason::SubmenuSwitch, source),
            });
        }
        if open_next && !target_disabled {
            self.open = Some(target_id.clone());
            actions.push(MenubarAction::OpenMenu {
                id: target_id,
                focus: MenubarOpenFocus::First,
                details: ChangeDetails::new(ChangeReason::TriggerPress, source),
            });
        } else {
            actions.push(MenubarAction::FocusTrigger(target_id));
        }
        actions
    }

    fn recompute_stop(&mut self) {
        let candidates: Vec<RovingCandidate> = self
            .items
            .iter()
            .map(|item| {
                RovingCandidate::new(&item.id)
                    .disabled(!self.config.disabled && item.disabled)
                    .focusable(self.config.disabled || !item.disabled)
            })
            .collect();
        self.stop = roving_stop(&candidates, self.stop.as_deref()).map(str::to_owned);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_menubar() -> MenubarModel {
        MenubarModel::new(
            MenubarConfig::default(),
            vec![
                MenubarItem::new("file", "File"),
                MenubarItem::new("edit", "Edit").disabled(true),
                MenubarItem::new("view", "View"),
                MenubarItem::new("help", "Help"),
            ],
        )
    }

    #[test]
    fn roving_focus_skips_disabled_and_menu_arrow_switches_open_menus() {
        let mut bar = sample_menubar();
        assert_eq!(bar.tab_stop(), Some("file"));

        // ArrowRight 跳过禁用的 Edit，聚焦 View。
        let actions = bar.trigger_keydown("file", Key::ArrowRight, None, false, Duration::ZERO);
        assert!(matches!(actions.as_slice(), [MenubarAction::FocusTrigger(id)] if id == "view"));
        assert_eq!(bar.tab_stop(), Some("view"));

        // ArrowDown 打开 View 菜单的首项。
        let open = bar.trigger_keydown("view", Key::ArrowDown, None, false, Duration::ZERO);
        assert!(matches!(
            open.as_slice(),
            [MenubarAction::OpenMenu { id, focus: MenubarOpenFocus::First, .. }] if id == "view"
        ));
        assert_eq!(bar.open_menu(), Some("view"));

        // 打开中的菜单按右箭头切换到 Help（先 SubmenuSwitch 关 View，再 TriggerPress 开 Help）。
        let outcome = bar.menu_arrow("view", true);
        let MenubarMenuArrowOutcome::Moved(switch) = outcome else {
            panic!("expected horizontal menubar switch");
        };
        assert_eq!(switch.len(), 2);
        assert!(matches!(
            &switch[0],
            MenubarAction::CloseMenu { id, restore_focus: false, details }
                if id == "view" && details.reason() == ChangeReason::SubmenuSwitch
        ));
        assert!(matches!(
            &switch[1],
            MenubarAction::OpenMenu { id, focus: MenubarOpenFocus::First, details }
                if id == "help" && details.reason() == ChangeReason::TriggerPress
        ));
        assert_eq!(bar.open_menu(), Some("help"));
    }

    #[test]
    fn hover_switch_works_only_in_menu_mode_and_survives_disabled_trigger() {
        let mut bar = sample_menubar();
        // 关闭状态下悬停不打开菜单。
        assert!(
            bar.trigger_pointer_enter("file", ChangeSource::Mouse)
                .is_empty()
        );

        // 点击打开 File 后，移到禁用的 Edit 关闭 File 但保持菜单模式，再移到 View 立即打开 View。
        let _ = bar.trigger_press("file", ChangeSource::Mouse);
        let hover_disabled = bar.trigger_pointer_enter("edit", ChangeSource::Mouse);
        assert!(
            matches!(hover_disabled.as_slice(), [MenubarAction::CloseMenu { id, .. }] if id == "file")
        );
        assert!(!bar.is_open());

        let hover_view = bar.trigger_pointer_enter("view", ChangeSource::Mouse);
        assert!(matches!(
            hover_view.as_slice(),
            [MenubarAction::OpenMenu { id, focus: MenubarOpenFocus::Popup, details }]
                if id == "view" && details.reason() == ChangeReason::TriggerHover
        ));
        assert_eq!(bar.open_menu(), Some("view"));
    }

    #[test]
    fn space_opens_menu_and_single_item_arrow_is_a_noop() {
        let mut bar = MenubarModel::new(
            MenubarConfig::default(),
            vec![MenubarItem::new("only", "Only")],
        );
        let opened = bar.trigger_keydown("only", Key::Space, None, false, Duration::ZERO);
        assert!(matches!(
            opened.as_slice(),
            [MenubarAction::OpenMenu { id, focus: MenubarOpenFocus::First, .. }] if id == "only"
        ));
        assert_eq!(bar.open_menu(), Some("only"));

        // 仅有一个可启用触发器时，按方向键不得触发同项先关再开。
        assert!(
            bar.trigger_keydown("only", Key::ArrowRight, None, false, Duration::ZERO)
                .is_empty()
        );
        assert!(
            bar.trigger_keydown("only", Key::Home, None, false, Duration::ZERO)
                .is_empty()
        );
        assert_eq!(bar.open_menu(), Some("only"));
    }
}
