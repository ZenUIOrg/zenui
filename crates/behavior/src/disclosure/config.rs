//! 展开/折叠策略与展开值所有权。

/// 同一组展开项的数量策略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DisclosurePolicy {
    /// 至多展开一项；展开新项会先收起当前展开项。
    Single,
    /// 各项独立展开，可以同时展开任意多项。
    #[default]
    Multiple,
}

impl DisclosurePolicy {
    /// 是否是单开策略。
    pub const fn is_single(self) -> bool {
        matches!(self, Self::Single)
    }

    /// 是否是多开策略。
    pub const fn is_multiple(self) -> bool {
        matches!(self, Self::Multiple)
    }
}

/// 展开值由谁拥有。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DisclosureOwnership {
    /// 行为拥有展开值：交互直接提交，并产生 Open/Close 命令。
    #[default]
    Uncontrolled,
    /// 父级拥有展开值：交互只产生 Open/Close 意图，父级经
    /// [`SetExpanded`](super::DisclosureEvent::SetExpanded) 同步后状态才改变。
    Controlled,
}

impl DisclosureOwnership {
    /// 展开值是否由父级控制。
    pub const fn is_controlled(self) -> bool {
        matches!(self, Self::Controlled)
    }
}

/// 展开/折叠行为配置。
///
/// 配置在行为定义构造时固定：策略与所有权都不在过渡中切换。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisclosureConfig {
    /// 展开数量策略。
    pub policy: DisclosurePolicy,
    /// 展开值所有权。
    pub ownership: DisclosureOwnership,
}

impl DisclosureConfig {
    /// 多开、非受控配置；多个 disclosure 默认互不影响。
    pub const fn multiple() -> Self {
        Self {
            policy: DisclosurePolicy::Multiple,
            ownership: DisclosureOwnership::Uncontrolled,
        }
    }

    /// 单开、非受控配置；accordion 一次只展开一项。
    pub const fn single() -> Self {
        Self {
            policy: DisclosurePolicy::Single,
            ownership: DisclosureOwnership::Uncontrolled,
        }
    }

    /// 替换展开数量策略。
    #[must_use]
    pub const fn policy(mut self, policy: DisclosurePolicy) -> Self {
        self.policy = policy;
        self
    }

    /// 替换展开值所有权。
    #[must_use]
    pub const fn ownership(mut self, ownership: DisclosureOwnership) -> Self {
        self.ownership = ownership;
        self
    }
}

impl Default for DisclosureConfig {
    fn default() -> Self {
        Self::multiple()
    }
}
