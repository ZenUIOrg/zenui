//! 展开/折叠意图与同步事件。

use super::DisclosureItem;

/// 展开/折叠行为的一次输入。
///
/// 用户意图（`Toggle`/`Expand`/`Collapse`）只在项存在且启用时生效；
/// [`SetExpanded`](Self::SetExpanded) 是父级或程序的权威同步，不受禁用
/// 影响。事件按值消费，重复应用是幂等的。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum DisclosureEvent<T> {
    /// 切换一项的展开值；状态由当前已提交值决定。
    Toggle(usize),
    /// 请求展开一项；已展开时是无操作。
    Expand(usize),
    /// 请求收起一项；已收起时是无操作。
    Collapse(usize),
    /// 权威同步一项的展开值。
    ///
    /// 受控父级用它回写最后的值；非受控模型也接受它作为程序化赋值。
    /// 禁用项同样可以被同步展开或收起，因为父级是权威。单开策略下同步
    /// 展开一项会收起其他已展开项。
    SetExpanded {
        /// 从零开始的项下标；越界时忽略。
        index: usize,
        /// 目标的展开值。
        expanded: bool,
    },
    /// 替换项列表。
    ///
    /// 按下标保留仍存在的展开值与待同步标记；被移除或越界的项丢弃。
    /// 被移除项此前处于展开（或已请求展开）时，行为发出 `Close` 命令，
    /// 让适配器关闭对应面板；单开策略下重复展开的保留项也只保留一个。
    ItemsChanged(Vec<DisclosureItem<T>>),
}
