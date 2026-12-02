//! 勾选行为的控件种类、所有权与初始门配置。

use super::ToggleValue;

/// 控件种类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToggleKind {
    /// 复选框：允许三态值。
    #[default]
    Checkbox,
    /// 开关：只有开与关两态。
    Switch,
}

impl ToggleKind {
    /// 是否允许某个值。
    pub const fn allows(self, value: ToggleValue) -> bool {
        match self {
            Self::Checkbox => true,
            Self::Switch => !value.is_mixed(),
        }
    }
}

/// 值所有权。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToggleOwnership {
    /// 行为拥有值：激活直接提交。
    #[default]
    Uncontrolled,
    /// 父级拥有值：激活只记录待同步值并产生一条命令。
    Controlled,
}

impl ToggleOwnership {
    /// 是否是受控所有权。
    pub const fn is_controlled(self) -> bool {
        matches!(self, Self::Controlled)
    }
}

/// 勾选行为配置。
///
/// 配置在行为构造时固定；运行期的启用与只读变化经
/// [`ToggleEvent::SetEnabled`](super::ToggleEvent::SetEnabled) 与
/// [`ToggleEvent::SetReadOnly`](super::ToggleEvent::SetReadOnly) 进入状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleConfig {
    /// 控件种类。
    pub kind: ToggleKind,
    /// 值所有权。
    pub ownership: ToggleOwnership,
    /// 初始是否接受交互。
    pub enabled: bool,
    /// 初始是否只读；只读拒绝用户意图，但父级同步仍权威。
    pub read_only: bool,
}

impl ToggleConfig {
    /// 非受控、启用、可写的复选框配置。
    pub const fn checkbox() -> Self {
        Self {
            kind: ToggleKind::Checkbox,
            ownership: ToggleOwnership::Uncontrolled,
            enabled: true,
            read_only: false,
        }
    }

    /// 非受控、启用、可写的开关配置。
    pub const fn switch() -> Self {
        Self {
            kind: ToggleKind::Switch,
            ..Self::checkbox()
        }
    }

    /// 替换控件种类。
    #[must_use]
    pub const fn kind(mut self, kind: ToggleKind) -> Self {
        self.kind = kind;
        self
    }

    /// 替换值所有权。
    #[must_use]
    pub const fn ownership(mut self, ownership: ToggleOwnership) -> Self {
        self.ownership = ownership;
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
        self.ownership = ToggleOwnership::Controlled;
        self
    }
}

impl Default for ToggleConfig {
    fn default() -> Self {
        Self::checkbox()
    }
}
