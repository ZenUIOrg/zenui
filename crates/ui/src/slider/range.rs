//! `RangeSlider`：双 thumb 范围滑块。

// 组件宏展开出的 render 函数沿用组件的 8 个 prop；显式 API 面比拆包更可读。
#![allow(clippy::too_many_arguments)]

use zenui_behavior::drag::{SliderMode, ValueRange};
use zenui_macro::component;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use super::adapter::{Callbacks, ChangeCallback, CommitCallback};
use super::mount::{SliderSpec, ValueProp, mount_slider};
use super::props::{RangeSliderCommitHandler, RangeSliderHandler, RangeSliderValue, SliderOptions};
use super::require_label;

/// 双 thumb 范围滑块。
///
/// 两个端点不可交叉：按下时选择离指针最近的 thumb，拖动只调整该 thumb，
/// 越过另一个端点时停在端点上；端点相等是合法状态。相等即最小间距，组件
/// 不提供可配置的最小间距。键盘只修改当前聚焦的 thumb；lower 的 `End` 与
/// upper 的 `Home` 停在对方上。
///
/// 两个 thumb 各自是辅助功能节点：名称默认是 `"{label} minimum"` 与
/// `"{label} maximum"`，可用 [`SliderOptions::thumb_labels`] 覆盖；每个
/// thumb 暴露自己的范围值。外层分组使用 `label` 作为组名称；轨道容器承载
/// 指针会话与 press intent 的焦点代理，不进入辅助功能树。
#[component(root = ::zenui_runtime)]
pub fn RangeSlider(
    label: impl Into<String>,
    value: RangeSliderValue,
    min: f64,
    max: f64,
    step: f64,
    on_change: RangeSliderHandler,
    on_change_end: RangeSliderCommitHandler,
    options: SliderOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "RangeSlider")?;
    if options.has_empty_thumb_label() {
        return Err(zenui_runtime::MountError::Component("RangeSlider"));
    }
    let range = ValueRange::new(min, max, step)
        .map_err(|_| zenui_runtime::MountError::Component("RangeSlider"))?;
    let thumb_labels = options.thumb_names(&label);
    mount_slider(SliderSpec {
        name: "RangeSlider",
        label,
        mode: SliderMode::Range,
        range,
        value: ValueProp::Range(value),
        options,
        callbacks: Callbacks {
            on_change: ChangeCallback::Range(on_change),
            on_change_end: CommitCallback::Range(on_change_end),
        },
        thumb_labels,
    })
}
