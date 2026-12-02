//! 拖拽与滑块的输入事件。
//!
//! 事件是平台中立的值：适配器把已提交的指针采样、键盘按键与布局几何
//! 转成这里的类型，行为只按当前状态解释它们。事件不携带 runtime、宿主机
//! 或 renderer 类型，也不保留历史。

use zenui_view::{Key, Point};

use super::auto_scroll::ScrollViewport;
use super::value::{SliderThumb, SliderValues, TrackGeometry};

/// 取消一次拖拽会话的原因。
///
/// 原因只用于诊断与测试；所有原因都把状态收束到
/// [`DragPhase::Cancelled`](super::DragPhase::Cancelled)，释放捕获并清除
/// 拖拽预览。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DragCancelReason {
    /// 宿主或系统取消了指针序列（`pointercancel`）。
    PointerCancel,
    /// 指针捕获被系统或另一个窗口夺走。
    CaptureLost,
    /// 窗口失焦。
    Blur,
    /// 窗口被隐藏。
    Hidden,
    /// 窗口被关闭。
    Closed,
    /// 目标在拖拽过程中被禁用。
    Disabled,
    /// 目标在拖拽过程中进入只读。
    ReadOnly,
}

/// 指针拖拽行为的一次输入。
///
/// `PointerDown` 的 `primary` 表示主指针上的主键（触控与笔为主触点）；
/// 适配器从 [`PointerEvent`](zenui_view::PointerEvent) 的指针类型与按键
/// 派生它。非主键按下不会开始会话。
///
/// 移动与抬起只匹配开始会话的指针身份；第二根指针、重复按下与不匹配的
/// 抬起都被忽略。位置使用窗口逻辑坐标。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragEvent {
    /// 主指针按下；开始待定会话并捕获指针。
    PointerDown {
        /// 宿主分配的指针身份。
        pointer_id: u32,
        /// 是否为主指针上的主键（触控/笔为主触点）。
        primary: bool,
        /// 按下位置（窗口逻辑坐标）。
        position: Point,
    },
    /// 指针移动；待定会话在移动达到阈值后进入拖拽。
    PointerMove {
        /// 宿主分配的指针身份。
        pointer_id: u32,
        /// 当前指针位置（窗口逻辑坐标）。
        position: Point,
    },
    /// 指针抬起；未达到阈值时完成点击候选，达到阈值时提交拖拽。
    PointerUp {
        /// 宿主分配的指针身份。
        pointer_id: u32,
    },
    /// `pointercancel`：取消同一指针的会话。
    PointerCancel {
        /// 宿主分配的指针身份。
        pointer_id: u32,
    },
    /// 捕获丢失：取消同一指针的会话。
    CaptureLost {
        /// 宿主分配的指针身份。
        pointer_id: u32,
    },
    /// 窗口失焦：取消进行中的会话。
    Blur,
    /// 窗口隐藏：取消进行中的会话。
    Hidden,
    /// 窗口关闭：取消进行中的会话。
    Closed,
    /// 应用显式取消（例如组件把只读或禁用投影成取消）。
    Cancel(DragCancelReason),
    /// 可交互性变化；禁用会取消进行中的会话。
    SetEnabled(bool),
    /// 更新 auto-scroll 使用的已提交滚动几何；`None` 关闭 auto-scroll。
    ///
    /// 几何必须来自已提交场景或宿主已应用的滚动偏移，行为不读取 renderer
    /// 状态，也不自行查询滚动容器。
    SetScrollViewport(Option<ScrollViewport>),
}

/// 滑块行为的一次输入。
///
/// 指针输入复用 [`DragEvent`]，因此同一套捕获、阈值与取消语义同时服务
/// 滑块、分栏与拖拽重排。键盘输入只使用方向键、Home/End 与 PageUp/PageDown；
/// 轨道、外部值与活动 thumb 变化经显式事件进入状态。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SliderEvent {
    /// 指针拖拽输入。
    Drag(DragEvent),
    /// 键盘调整；方向键与 Page 键按配置的轴和步长移动值。
    Key(Key),
    /// 切换键盘活动的 thumb；单选滑块始终使用 lower。
    SetActiveThumb(SliderThumb),
    /// 外部写入值：受控 prop 同步或辅助技术的范围写入。
    ///
    /// 值按范围量化、夹取并保持范围端点顺序后生效；它不建立或取消指针
    /// 会话，也不受只读门限制——外部权威值在只读时仍可更新。
    SetValues(SliderValues),
    /// 进入或离开只读；进入只读会取消进行中的拖拽。
    SetReadOnly(bool),
    /// 更新滑块轨道几何（窗口逻辑坐标下最小/最大值的物理位置）。
    SetTrack(TrackGeometry),
}
