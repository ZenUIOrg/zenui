//! 菜单导航、打开值所有权与激活策略配置。

use std::time::Duration;

use zenui_runtime::Typeahead;

use crate::roving::RovingDirection;

/// 菜单根打开值与勾选值由谁拥有。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MenuOwnership {
    /// 行为拥有根打开值与勾选值：交互直接提交并产生 Open/Close 命令。
    #[default]
    Uncontrolled,
    /// 父级拥有根打开值与勾选值：交互只产生 Open/Close/Activate 意图，
    /// 父级经 `SetOpen`/`SetChecked` 同步。
    ///
    /// 子菜单的展开属于菜单内部导航，不受该所有权影响；根打开期间子菜单
    /// 正常开合。打开/关闭请求等待父级同步期间，行为忽略导航输入。
    Controlled,
}

impl MenuOwnership {
    /// 根打开值是否由父级控制。
    pub const fn is_controlled(self) -> bool {
        matches!(self, Self::Controlled)
    }
}

/// 菜单行为配置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MenuConfig {
    /// 逻辑方向；`Rtl` 交换“打开子菜单”与“关闭子菜单”的左右方向键。
    /// 上下导航与 Home/End 不受影响。
    pub direction: RovingDirection,
    /// 当前层越过首尾时是否循环；`false` 时在边界停住。
    pub wrap: bool,
    /// typeahead 累积的重置间隔。
    pub typeahead_timeout: Duration,
    /// 根打开值与勾选值的所有权。
    pub ownership: MenuOwnership,
    /// 关闭菜单时是否发出还焦点的 `Focus` 命令：根菜单还给 trigger，子菜单
    /// 还给父项。与 popup 的 `FocusRestore` 组合时关闭它，避免两处同时还焦点。
    pub focus_return: bool,
    /// 激活动作/复选/单选项后是否关闭整棵菜单。
    pub close_on_activate: bool,
    /// 初始状态是否已打开：为真时 `initial()` 建立根层并把第一个启用项设为
    /// 活动项，不产生命令。它服务随挂载即可见的面板与已打开的下拉菜单；
    /// 初始打开不发 `Open`，适配器把 overlay 的初始 `open` 直接对齐到该状态。
    pub initially_open: bool,
}

impl MenuConfig {
    /// 非受控、LTR、循环、默认 typeahead 超时、初始关闭、关闭时还焦点、
    /// 激活后关闭。
    pub const fn new() -> Self {
        Self {
            direction: RovingDirection::Ltr,
            wrap: true,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
            ownership: MenuOwnership::Uncontrolled,
            focus_return: true,
            close_on_activate: true,
            initially_open: false,
        }
    }

    /// 替换逻辑方向。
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

    /// 替换 typeahead 重置间隔。
    #[must_use]
    pub const fn typeahead_timeout(mut self, timeout: Duration) -> Self {
        self.typeahead_timeout = timeout;
        self
    }

    /// 替换根打开值与勾选值的所有权。
    #[must_use]
    pub const fn ownership(mut self, ownership: MenuOwnership) -> Self {
        self.ownership = ownership;
        self
    }

    /// 替换关闭菜单时是否发出还焦点命令。
    #[must_use]
    pub const fn focus_return(mut self, focus_return: bool) -> Self {
        self.focus_return = focus_return;
        self
    }

    /// 替换激活后是否关闭菜单。
    #[must_use]
    pub const fn close_on_activate(mut self, close: bool) -> Self {
        self.close_on_activate = close;
        self
    }

    /// 替换初始打开状态；初始打开不产生命令，只建立根层与活动项。
    #[must_use]
    pub const fn initially_open(mut self, open: bool) -> Self {
        self.initially_open = open;
        self
    }

    /// 在 LTR 下右方向键是否打开子菜单；RTL 下相反。
    pub const fn opens_with_right(self) -> bool {
        matches!(self.direction, RovingDirection::Ltr)
    }
}

impl Default for MenuConfig {
    fn default() -> Self {
        Self::new()
    }
}
