//! roving 组的一个成员：稳定目标、显示文本与禁用标记。

/// roving 组的一个成员。
///
/// `target` 是行为产生 [`Command::Focus`](crate::kernel::Command::Focus) 时
/// 携带的值：生产组件用 `ElementRef`，测试用可比较的标签。`label` 只参与
/// typeahead 前缀匹配，不参与渲染。成员顺序就是调用方的逻辑顺序，模型不会
/// 按 `target` 或 `label` 猜测身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RovingItem<T> {
    target: T,
    label: String,
    disabled: bool,
}

impl<T> RovingItem<T> {
    /// 创建一个启用成员。
    pub fn new(target: T, label: impl Into<String>) -> Self {
        Self {
            target,
            label: label.into(),
            disabled: false,
        }
    }

    /// 创建一个禁用成员。
    pub fn disabled(target: T, label: impl Into<String>) -> Self {
        Self {
            target,
            label: label.into(),
            disabled: true,
        }
    }

    /// 按标志创建成员。
    pub fn with_disabled(target: T, label: impl Into<String>, disabled: bool) -> Self {
        Self {
            target,
            label: label.into(),
            disabled,
        }
    }

    /// 焦点命令携带的目标。
    pub const fn target(&self) -> &T {
        &self.target
    }

    /// typeahead 匹配用的显示文本。
    pub fn label(&self) -> &str {
        &self.label
    }

    /// 成员是否禁用；禁用成员不参与方向移动与 typeahead。
    pub const fn is_disabled(&self) -> bool {
        self.disabled
    }
}
