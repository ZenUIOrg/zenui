//! 单选组的导航轴、方向、循环与选择所有权配置。

use crate::roving::{RovingAxis, RovingDirection};
use crate::selection::SelectionOwnership;

/// 单选组行为配置。
///
/// 导航字段原样传给内部的
/// [`RovingBehavior`](crate::roving::RovingBehavior)；选择所有权原样传给
/// [`SelectionModel`](crate::selection::SelectionModel)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RadioConfig {
    /// 选择值的所有权。
    pub selection: SelectionOwnership,
    /// 接受的方向键轴。
    pub axis: RovingAxis,
    /// 水平移动的逻辑方向；`Rtl` 交换左右方向键。
    pub direction: RovingDirection,
    /// 越过首尾时是否循环。
    pub wrap: bool,
    /// 初始是否接受交互。
    pub enabled: bool,
    /// 初始是否只读；只读移动焦点但不改变选择。
    pub read_only: bool,
}

impl RadioConfig {
    /// 非受控、水平、LTR、循环、启用且可写的单选组。
    pub const fn horizontal() -> Self {
        Self {
            selection: SelectionOwnership::Uncontrolled,
            axis: RovingAxis::Horizontal,
            direction: RovingDirection::Ltr,
            wrap: true,
            enabled: true,
            read_only: false,
        }
    }

    /// 垂直组：只接受上下方向键，其余同 [`horizontal`](Self::horizontal)。
    pub const fn vertical() -> Self {
        Self {
            axis: RovingAxis::Vertical,
            ..Self::horizontal()
        }
    }

    /// 双轴组：四个方向键沿同一逻辑顺序移动。
    pub const fn both() -> Self {
        Self {
            axis: RovingAxis::Both,
            ..Self::horizontal()
        }
    }

    /// 替换选择所有权。
    #[must_use]
    pub const fn selection(mut self, selection: SelectionOwnership) -> Self {
        self.selection = selection;
        self
    }

    /// 替换导航轴。
    #[must_use]
    pub const fn axis(mut self, axis: RovingAxis) -> Self {
        self.axis = axis;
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

    /// 替换初始启用状态。
    #[must_use]
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// 替换初始只读状态。
    #[must_use]
    pub const fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// 受控配置；其余字段保持当前值。
    #[must_use]
    pub const fn controlled(mut self) -> Self {
        self.selection = SelectionOwnership::Controlled;
        self
    }
}

impl Default for RadioConfig {
    fn default() -> Self {
        Self::horizontal()
    }
}
