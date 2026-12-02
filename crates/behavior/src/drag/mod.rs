//! 拖拽与滑块行为：捕获、阈值、值映射、键盘调整、auto-scroll 与预览。
//!
//! [`DragBehavior`] 是滑块、范围滑块、分栏与拖拽重排共享的指针会话：
//! 按下捕获指针并进入待定，位移达到阈值后成为拖拽，抬起提交；
//! `pointercancel`、捕获丢失、失焦、隐藏、关闭、禁用与显式取消都收束到
//! 取消并释放捕获。会话不读取宿主、renderer 或元素矩形，位置与滚动几何
//! 都由适配器以已提交值送入。
//!
//! [`SliderBehavior`] 在同一会话上映射值：按下与移动按轨道几何选择 thumb、
//! 量化到显式步长并夹到 `[min, max]`；范围 thumb 不交叉；方向键、Home/End
//! 与 PageUp/PageDown 只调整活动 thumb。只读或禁用的滑块不建立捕获，进行中
//! 的会话被取消且值不变。
//!
//! [`DragState::auto_scroll`] 只使用适配器最近一次送来的
//! [`ScrollViewport`]；行为不查询滚动容器，也不写滚动偏移。适配器把建议
//! 增量交给 runtime 的滚动能力，下一 turn 的已提交几何再回到状态。
//!
//! 一次手势最多产生一种语义：待定会话未达到阈值时抬起仍是点击候选；
//! 拖拽、已提交或已取消之后，[`DragState::suppresses_click`] 为真，适配器
//! 应消费抬起事件，阻止同一次交互再激活 click。
//!
//! 生命周期跟随 [`BehaviorHost`](crate::kernel::BehaviorHost)：状态按实例
//! 保存在挂载 owner 上，捕获与释放是 [`Command`](crate::kernel::Command) 意图，由组件适配器落到
//! 元素引用；行为不持有元素引用，也不登记全局状态。

mod auto_scroll;
mod event;
mod session;
mod slider;
mod value;

pub use auto_scroll::{AutoScroll, DragAxis, ScrollViewport};
pub use event::{DragCancelReason, DragEvent, SliderEvent};
pub use session::{DragBehavior, DragPhase, DragPreview, DragSettings, DragState};
pub use slider::{SliderBehavior, SliderConfig, SliderMode, SliderState};
pub use value::{SliderThumb, SliderValues, TrackGeometry, ValueRange, ValueRangeError};

#[cfg(test)]
mod tests;
