//! tabs 行为的输入事件。

use std::time::Duration;

use zenui_view::Key;

use super::TabItem;

/// tabs 行为的一次输入意图。
///
/// 适配器负责把平台输入翻译成语义事件：方向键/Home/End 与已提交文本进入
/// 导航；Enter/Space 与指针点击进入激活（[`Select`](Self::Select)）。
/// `Focus` 与 `FocusLost` 报告焦点事实，`SetSelected` 是受控父级的权威
/// 同步；`ItemsChanged` 替换 tab 列表。
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum TabsEvent<T> {
    /// 一个逻辑键。
    ///
    /// 方向键/Home/End 按配置移动；Enter/Space 激活当前 tab；其他键不改
    /// 状态。事件不携带修饰键快照，适配器应过滤 Ctrl/Alt/Meta 组合。
    Key(Key),
    /// 一段已提交的可打印文本与注入时钟读数，用于 typeahead。
    Text {
        /// 已提交文本；IME 组合在提交后才进入这里。
        text: String,
        /// 构造事件时的注入时钟读数。
        now: Duration,
    },
    /// 外部焦点落到某个 tab（键盘 Tab、辅助技术或程序化聚焦，或直接派发给行为层）。
    ///
    /// 行为记忆 tab stop；自动激活模式下同时选择该 tab。禁用 tab 也可以
    /// 被记录为焦点事实，但不会被选择。
    Focus(usize),
    /// 仅同步 roving tab stop 到当前真实持有焦点的 tab，不触发自动选择也不发射命令。
    ///
    /// 用于宿主指针按下先聚焦 tab（把选择留给随后的点击手势，避免取消或受控忽略时
    /// 重复发出 `FocusIn` 与 `ItemPress`），以及选择回调取消后恢复已选 tab 时保持
    /// tab stop 记忆与真实焦点所在 tab 一致。
    SyncFocus(usize),
    /// tablist 失去焦点；清空 typeahead 累积，保留记忆的 tab stop。
    FocusLost,
    /// 替换首选 tab；越界下标按没有首选处理。
    SetPreferred(Option<usize>),
    /// 受控父级同步已选中的 tab。
    ///
    /// `Some(index)` 是权威值，即使下标越界或 tab 禁用也照原样保存，由
    /// 适配器查询 stale 状态；`None` 清空选择。同步不产生命令，只把
    /// tab stop 记忆移到选中的 tab。
    SetSelected(Option<usize>),
    /// 指针或辅助技术激活一个 tab。
    ///
    /// 禁用或越界下标被忽略；激活选择该 tab，但不产生焦点命令（指针本身
    /// 已经聚焦，辅助技术动作的焦点由适配器负责）。
    Select(usize),
    /// 替换 tab 列表。
    ///
    /// 导航按 roving 语义按下标保留活动位置；选择值保持原来的下标，若新
    /// 列表更短则成为 stale（[`super::TabsState::selected`] 返回 `None`），不会
    /// 静默改写。
    ItemsChanged(Vec<TabItem<T>>),
}
