//! 单选组的输入事件。

use zenui_view::Key;

use super::RadioItem;

/// 单选组的一次输入。
///
/// 适配器把平台输入翻译成语义事件：方向键/Home/End 进入
/// [`Key`](Self::Key)，Space/Enter 与指针/辅助技术激活进入
/// [`Select`](Self::Select)；焦点事实由 [`Focus`](Self::Focus) 报告，
/// [`SetSelected`](Self::SetSelected) 是受控父级的权威同步。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RadioEvent<T> {
    /// 一个逻辑键。
    ///
    /// 本轴方向键与 Home/End 移动焦点并选择新项；Space/Enter 选择当前
    /// 项；其他键不改变状态。事件不携带修饰键快照，适配器应过滤
    /// Ctrl/Alt/Meta 组合。
    Key(Key),
    /// 外部焦点落到某个成员（Tab、指针按压或程序化聚焦）。
    ///
    /// 只记忆活动位置与 tab stop，不改变选择；禁用成员也可以被记录为
    /// 焦点事实。
    Focus(usize),
    /// 组失去焦点；保留记忆的活动位置。
    FocusLost,
    /// 指针、access key 或辅助技术激活一个成员。
    ///
    /// 禁用或越界成员被忽略；组禁用或只读时整个事件被忽略。选择是替换
    /// 而不是清空，因此再次激活当前项不会让单选组变成空选择。
    Select(usize),
    /// 受控父级同步已选中的成员。
    ///
    /// `Some(index)` 是权威值，即使下标越界或成员禁用也照原样保存，由
    /// 适配器查询 stale 状态；`None` 清空选择。同步清除待同步提案，并把
    /// tab stop 记忆移到选中的成员，不产生焦点命令。
    SetSelected(Option<usize>),
    /// 改变组是否接受用户意图；值不变。
    SetEnabled(bool),
    /// 改变组只读状态；只读移动焦点但不改变选择。
    SetReadOnly(bool),
    /// 替换成员列表。
    ///
    /// 选择值保持原来的下标；列表变短后成为 stale，不会静默改写。
    ItemsChanged(Vec<RadioItem<T>>),
}
