//! 勾选行为的公开状态。

use super::ToggleValue;

/// 一个勾选控件的可观察状态。
///
/// `value` 是已提交值；`pending` 只在受控模式下记录尚未同步的请求。
/// 状态不包含渲染、焦点或辅助技术投影；组件适配器按 `value`/`pending`
/// 读取当前语义，并把启用与只读投射成元素属性。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToggleState<T> {
    target: T,
    value: ToggleValue,
    pending: Option<ToggleValue>,
    enabled: bool,
    read_only: bool,
}

impl<T> ToggleState<T> {
    pub(crate) const fn new(target: T, value: ToggleValue, enabled: bool, read_only: bool) -> Self {
        Self {
            target,
            value,
            pending: None,
            enabled,
            read_only,
        }
    }

    /// 命令目标；与行为构造时给出的目标相同。
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// 当前已提交值。
    pub const fn value(&self) -> ToggleValue {
        self.value
    }

    /// 尚未被父级同步的请求；只在受控模式出现。
    pub const fn pending(&self) -> Option<ToggleValue> {
        self.pending
    }

    /// 是否接受用户意图。
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 是否只读。
    pub const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// 用户激活是否会被接受；禁用与只读都拒绝。
    pub const fn can_activate(&self) -> bool {
        self.enabled && !self.read_only
    }
}

impl<T> ToggleState<T> {
    pub(crate) fn commit(mut self, value: ToggleValue) -> Self {
        self.value = value;
        self.pending = None;
        self
    }

    pub(crate) fn request(mut self, value: ToggleValue) -> Self {
        self.pending = Some(value);
        self
    }

    pub(crate) fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub(crate) fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }
}
