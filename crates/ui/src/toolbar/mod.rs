//! `Toolbar`：动作分组、roving 焦点与辅助功能工具栏语义。
//!
//! 工具栏是动作组件的组合容器，不复制按下语义：`ToolbarButton` 与
//! `ToolbarIconButton` 经 [`Pressable`](zenui_behavior::pressable::Pressable)
//! 适配挂载，`ToolbarToggleButton` 经原生 `<button>` 与独立 `Toggle` 状态机挂载，
//! 指针、Enter/Space、助记符与辅助技术激活各走唯一路径。容器只补两件事：
//!
//! - 分组：相邻分组之间渲染 `role=separator` 的竖直分隔线；动作成员是
//!   分组元素的直接子级。
//! - 焦点：默认 roving 策略把整组解析为唯一 tab stop，方向键/Home/End 与
//!   typeahead 在成员间移动；`Sequential` 策略保留每个启用成员的自然 Tab
//!   顺序，不安装 roving。
//!
//! 指针点击成员由动作组件自行聚焦；键盘移动只改变焦点，不激活成员。
//! 工具栏根是 `role=toolbar`，分组在声明名称时发布 `role=group`。

mod adapter;
mod styles;

use std::fmt;
use std::time::Duration;

use zenui_behavior::roving::RovingDirection;
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read, Typeahead};

use crate::action::{ActionOptions, ActivateHandler, IconActionOptions};
use crate::control::BoolChange;
use crate::toggle::ToggleValue;

/// 一个文本动作成员。
///
/// `label` 同时是可见文本与可访问名称；`options` 决定变体、尺寸、图标与
/// 助记符。`disabled` 在挂载时固定，因为 roving 成员列表不随挂载后读源
/// 变化；`options` 里的动态禁用/加载值也只按挂载时快照处理。
pub struct ToolbarButton {
    label: String,
    on_click: ActivateHandler,
    options: ActionOptions,
    disabled: bool,
}

impl ToolbarButton {
    /// 创建一个启用成员。
    pub fn new(label: impl Into<String>, on_click: impl Into<ActivateHandler>) -> Self {
        Self {
            label: label.into(),
            on_click: on_click.into(),
            options: ActionOptions::default(),
            disabled: false,
        }
    }

    /// 替换动作选项；禁用/加载读源只取挂载时的快照。
    #[must_use]
    pub fn options(mut self, options: ActionOptions) -> Self {
        self.options = options;
        self
    }

    /// 固定禁用状态；禁用成员离开 roving 组与 Tab 顺序。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl fmt::Debug for ToolbarButton {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarButton")
            .field("label", &self.label)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// 一个只含图标的动作成员。
pub struct ToolbarIconButton {
    label: String,
    icon: zenui_asset::IconGlyph,
    on_click: ActivateHandler,
    options: IconActionOptions,
    disabled: bool,
}

impl ToolbarIconButton {
    /// 创建一个启用成员；`label` 是辅助技术名称。
    pub fn new(
        label: impl Into<String>,
        icon: zenui_asset::IconGlyph,
        on_click: impl Into<ActivateHandler>,
    ) -> Self {
        Self {
            label: label.into(),
            icon,
            on_click: on_click.into(),
            options: IconActionOptions::default(),
            disabled: false,
        }
    }

    /// 替换动作选项；禁用/加载读源只取挂载时的快照。
    #[must_use]
    pub fn options(mut self, options: IconActionOptions) -> Self {
        self.options = options;
        self
    }

    /// 固定禁用状态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl fmt::Debug for ToolbarIconButton {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarIconButton")
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// 一个带持久按下状态的成员。
pub struct ToolbarToggleButton {
    label: String,
    pressed: ToggleValue,
    on_change: BoolChange,
    options: ActionOptions,
    disabled: bool,
}

impl ToolbarToggleButton {
    /// 创建一个启用成员；`pressed` 的受控/非受控语义与 [`crate::Toggle`] 相同。
    pub fn new(
        label: impl Into<String>,
        pressed: impl Into<ToggleValue>,
        on_change: impl Into<BoolChange>,
    ) -> Self {
        Self {
            label: label.into(),
            pressed: pressed.into(),
            on_change: on_change.into(),
            options: ActionOptions::default(),
            disabled: false,
        }
    }

    /// 替换动作选项；禁用/加载读源只取挂载时的快照。
    #[must_use]
    pub fn options(mut self, options: ActionOptions) -> Self {
        self.options = options;
        self
    }

    /// 固定禁用状态。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl fmt::Debug for ToolbarToggleButton {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolbarToggleButton")
            .field("label", &self.label)
            .field("disabled", &self.disabled)
            .finish_non_exhaustive()
    }
}

/// 工具栏中的一个动作成员。
#[derive(Debug)]
#[non_exhaustive]
pub enum ToolbarItem {
    /// 文本按钮。
    Button(ToolbarButton),
    /// 图标按钮。
    IconButton(ToolbarIconButton),
    /// 切换按钮。
    ToggleButton(ToolbarToggleButton),
}

impl From<ToolbarButton> for ToolbarItem {
    fn from(item: ToolbarButton) -> Self {
        Self::Button(item)
    }
}

impl From<ToolbarIconButton> for ToolbarItem {
    fn from(item: ToolbarIconButton) -> Self {
        Self::IconButton(item)
    }
}

impl From<ToolbarToggleButton> for ToolbarItem {
    fn from(item: ToolbarToggleButton) -> Self {
        Self::ToggleButton(item)
    }
}

/// 一组相邻动作；分组之间自动渲染分隔线。
#[derive(Debug, Default)]
pub struct ToolbarGroup {
    label: Option<String>,
    items: Vec<ToolbarItem>,
}

impl ToolbarGroup {
    /// 创建一个没有辅助技术名称的分组；成员可以是任意
    /// `Into<ToolbarItem>` 的动作成员。
    pub fn new<I, T>(items: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<ToolbarItem>,
    {
        Self {
            label: None,
            items: items.into_iter().map(Into::into).collect(),
        }
    }

    /// 创建一个命名分组；名称发布为 `role=group` 的可访问名称。
    pub fn labeled<I, T>(label: impl Into<String>, items: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<ToolbarItem>,
    {
        Self {
            label: Some(label.into()),
            items: items.into_iter().map(Into::into).collect(),
        }
    }
}

/// 工具栏的焦点策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToolbarFocus {
    /// 组内唯一 tab stop；方向键/Home/End 与 typeahead 移动焦点。
    #[default]
    Roving,
    /// 每个启用成员都是自然 Tab 顺序中的 tab stop，不安装 roving。
    Sequential,
}

/// 工具栏配置。
///
/// 默认 roving、LTR、首尾循环与行为层默认 typeahead 超时。方向只影响
/// 水平移动；`Sequential` 下导航配置不生效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToolbarOptions {
    focus: ToolbarFocus,
    direction: RovingDirection,
    wrap: bool,
    typeahead_timeout: Duration,
}

impl ToolbarOptions {
    /// roving、LTR、循环与默认 typeahead 超时。
    pub const fn new() -> Self {
        Self {
            focus: ToolbarFocus::Roving,
            direction: RovingDirection::Ltr,
            wrap: true,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
        }
    }

    /// 替换焦点策略。
    #[must_use]
    pub const fn focus(mut self, focus: ToolbarFocus) -> Self {
        self.focus = focus;
        self
    }

    /// 使用顺序聚焦：每个启用成员保留自然 Tab 顺序。
    #[must_use]
    pub const fn sequential(mut self) -> Self {
        self.focus = ToolbarFocus::Sequential;
        self
    }

    /// 替换水平逻辑方向；`Rtl` 交换左右方向键。
    #[must_use]
    pub const fn direction(mut self, direction: RovingDirection) -> Self {
        self.direction = direction;
        self
    }

    /// 替换首尾循环策略。
    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// 替换 typeahead 累积的重置间隔。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }
}

impl Default for ToolbarOptions {
    fn default() -> Self {
        Self::new()
    }
}

/// 一组动作控件的容器。
///
/// 成员在挂载时固定；分组之间自动渲染分隔线。默认 roving 焦点让整组只有
/// 一个 tab stop，方向键与 typeahead 跳过禁用成员。工具栏不实现溢出菜单：
/// 空间不足时换行，不裁掉任一成员。
#[component(root = ::zenui_runtime)]
pub fn Toolbar(
    groups: Vec<ToolbarGroup>,
    label: impl Into<Read<String>>,
    options: ToolbarOptions,
) -> MountResult<MountPlan> {
    adapter::mount_toolbar(groups, label.into(), options)
}

/// 一个已冻结禁用状态、等待装配的成员。
struct PreparedItem {
    label: String,
    disabled: bool,
    kind: PreparedKind,
}

enum PreparedKind {
    Button {
        on_click: ActivateHandler,
        options: ActionOptions,
    },
    IconButton {
        icon: zenui_asset::IconGlyph,
        on_click: ActivateHandler,
        options: IconActionOptions,
    },
    ToggleButton {
        pressed: ToggleValue,
        on_change: BoolChange,
        options: ActionOptions,
    },
}

#[cfg(test)]
mod tests;
