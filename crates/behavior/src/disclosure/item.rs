//! 展开组的一个成员：焦点/面板目标与禁用标记。

/// 展开组的一个成员。
///
/// `target` 是行为产生命令时携带的值：生产组件用
/// [`ElementRef`](zenui_runtime::ElementRef)，测试可用可比较的标签。成员
/// 顺序就是调用方的逻辑顺序；禁用成员仍是组的一部分，但拒绝用户的展开/
/// 折叠意图。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisclosureItem<T> {
    target: T,
    disabled: bool,
}

impl<T> DisclosureItem<T> {
    /// 创建一个启用成员。
    pub const fn new(target: T) -> Self {
        Self {
            target,
            disabled: false,
        }
    }

    /// 创建一个禁用成员。
    pub const fn disabled(target: T) -> Self {
        Self {
            target,
            disabled: true,
        }
    }

    /// 按标志创建成员。
    pub const fn with_disabled(target: T, disabled: bool) -> Self {
        Self { target, disabled }
    }

    /// 命令携带的目标。
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// 成员是否禁用。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }
}
