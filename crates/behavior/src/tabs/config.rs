//! tabs 激活模式与导航/选择配置。

use std::time::Duration;

use zenui_runtime::Typeahead;

use crate::roving::RovingDirection;
use crate::selection::SelectionOwnership;

/// tab 的激活模式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TabActivation {
    /// 焦点移动即选择；方向键与 typeahead 在移动后提交选择。
    #[default]
    Automatic,
    /// 焦点移动只改 tab stop；Enter/Space 或指针激活才选择。
    Manual,
}

impl TabActivation {
    /// 是否是自动激活。
    pub const fn is_automatic(self) -> bool {
        matches!(self, Self::Automatic)
    }

    /// 是否是手动激活。
    pub const fn is_manual(self) -> bool {
        matches!(self, Self::Manual)
    }
}

/// tabs 行为配置。
///
/// 导航配置（方向、循环、typeahead 超时）原样传给内部的
/// [`RovingBehavior`](crate::roving::RovingBehavior)；选择所有权原样传给
/// [`SelectionModel`](crate::selection::SelectionModel)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabsConfig {
    /// 箭头/typeahead 移动是否同时选择。
    pub activation: TabActivation,
    /// 选择值的所有权。
    pub selection: SelectionOwnership,
    /// 水平移动的逻辑方向；`Rtl` 交换左右方向键。
    pub direction: RovingDirection,
    /// 越过首尾时是否循环。
    pub wrap: bool,
    /// typeahead 累积的重置间隔。
    pub typeahead_timeout: Duration,
}

impl TabsConfig {
    /// 自动激活、LTR、循环、非受控选择与默认 typeahead 超时。
    pub const fn automatic() -> Self {
        Self {
            activation: TabActivation::Automatic,
            selection: SelectionOwnership::Uncontrolled,
            direction: RovingDirection::Ltr,
            wrap: true,
            typeahead_timeout: Typeahead::DEFAULT_TIMEOUT,
        }
    }

    /// 手动激活，其余同 [`automatic`](Self::automatic)。
    pub const fn manual() -> Self {
        Self {
            activation: TabActivation::Manual,
            ..Self::automatic()
        }
    }

    /// 替换激活模式。
    #[must_use]
    pub const fn activation(mut self, activation: TabActivation) -> Self {
        self.activation = activation;
        self
    }

    /// 替换选择值所有权。
    #[must_use]
    pub const fn selection(mut self, selection: SelectionOwnership) -> Self {
        self.selection = selection;
        self
    }

    /// 替换水平方向。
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
}

impl Default for TabsConfig {
    fn default() -> Self {
        Self::automatic()
    }
}
