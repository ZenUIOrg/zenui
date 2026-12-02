//! 勾选行为的输入事件。

use super::ToggleValue;

/// 勾选行为的一次输入。
///
/// [`Activate`](Self::Activate) 是用户激活（click、Space、access key）：
/// 新值由当前值推导。 [`Request`](Self::Request) 是辅助技术或适配器提出的
/// 明确目标值；两者都受禁用与只读门约束。[`SetValue`](Self::SetValue) 是
/// 父级的权威同步，不受门限制，重复同步同一个值是幂等的。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ToggleEvent {
    /// 用户激活：按当前值翻转；部分选中变成开启。
    Activate,
    /// 请求一个明确目标值。
    ///
    /// 开关上的 `Mixed`、与当前值相同的目标都是无操作。受控模式下重复
    /// 请求同一个待同步值不会再次产生命令。
    Request(ToggleValue),
    /// 权威同步已提交值。
    ///
    /// 父级回写后清除待同步值；开关上的 `Mixed` 被拒绝，当前值保持不变。
    SetValue(ToggleValue),
    /// 改变是否接受用户意图；关闭时丢弃未完成的按压语义，值不变。
    SetEnabled(bool),
    /// 改变只读状态；只读拒绝用户意图，父级同步仍权威。
    SetReadOnly(bool),
}
