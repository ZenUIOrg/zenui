//! roving 行为的输入事件。

use std::time::Duration;

use zenui_view::Key;

use super::RovingItem;

/// roving 行为的一次输入意图。
///
/// 适配器负责把平台输入翻译成意图：只有本轴方向键与 Home/End 进入
/// [`RovingEvent::Key`]；无 Ctrl/Alt/Meta 修饰的可打印输入与 IME 提交文本
/// 进入 [`RovingEvent::Text`]。组合中的 preedit 留在文本编辑器里，不作为
/// 事件上送，因此行为不会吞掉 IME 组合或普通按键。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum RovingEvent<T> {
    /// 一个逻辑键。
    ///
    /// 只映射本轴方向键与 Home/End；交叉轴、Escape、Enter、Tab、Space 与
    /// 可打印字符等其它键不改变状态、不产生命令，由适配器交给其它行为。
    /// 事件不携带修饰键快照：适配器负责过滤 Ctrl/Alt/Meta 组合，不把它们
    /// 作为导航上送。
    Key(Key),
    /// 一段已提交的可打印文本与注入时钟读数。
    ///
    /// `now` 来自 `BehaviorHost::now()`；累积超过配置的超时后从本段文本
    /// 重新开始。空白与控制字符的处理由适配器决定：包含控制字符的文本
    /// 在此被整体忽略。
    Text {
        /// 已提交文本；IME 组合在提交后才进入这里。
        text: String,
        /// 构造事件时的注入时钟读数。
        now: Duration,
    },
    /// 焦点经指针或程序移到了成员；只记忆位置，不产生焦点命令。
    ///
    /// 禁用成员也可以被记录：外部焦点是事实，tab stop 解析仍会跳过它。
    Focus(usize),
    /// 组失去焦点；清空 typeahead 累积，保留记忆的活动成员。
    FocusLost,
    /// 替换首选成员；越界下标按没有首选处理。
    SetPreferred(Option<usize>),
    /// 替换成员列表。
    ///
    /// 活动下标越界时被清除；仍在下标范围内时保持。重排不会按业务身份
    /// 自动跟随，调用方应在重排后用 [`RovingEvent::Focus`] 重新记忆。
    ItemsChanged(Vec<RovingItem<T>>),
}
