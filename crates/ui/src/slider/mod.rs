//! 滑块与范围滑块组件。
//!
//! `Slider` 与 `RangeSlider` 是 `zenui-behavior` 拖拽行为的组件适配器：
//! 组件创建元素引用与行为宿主，把指针、键盘与辅助技术输入喂给
//! [`SliderBehavior`](zenui_behavior::drag::SliderBehavior)，再把
//! `CapturePointer`/`ReleasePointer` 命令落回轨道元素。组件的值状态只存在
//! 于行为宿主中；可见填充、值文本与快照语义都从同一份已提交值派生。
//!
//! 方向是显式选项：组件层没有窗口环境查询，调用方必须让
//! [`SliderOptions::direction`] 与窗口方向一致。轨道填充的物理镜像由布局
//! 方向完成，键盘增减与指针映射由选项决定。

mod adapter;
mod mount;
mod props;
mod range;
mod single;

#[cfg(test)]
mod tests;

pub use props::{
    RangeSliderCommitHandler, RangeSliderHandler, RangeSliderValue, SliderCommitHandler,
    SliderFlag, SliderHandler, SliderOptions, SliderOrientation, SliderValue,
};
pub use range::RangeSlider;
pub use single::Slider;

use zenui_runtime::MountResult;

/// 动作组件必须能导出可访问名称；空标签在挂载期拒绝。
pub(super) fn require_label(label: &str, component: &'static str) -> MountResult<()> {
    if label.trim().is_empty() {
        Err(zenui_runtime::MountError::Component(component))
    } else {
        Ok(())
    }
}
