//! `Slider`：单值滑块。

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
use super::props::{SliderCommitHandler, SliderHandler, SliderOptions, SliderValue};
use super::require_label;

/// 单值滑块。
///
/// 值状态由 [`SliderBehavior`](zenui_behavior::drag::SliderBehavior) 拥有：
/// 指针按下即按轨道位置量化取值，移动连续跟随，抬起结束手势；方向键、Home/End 与
/// PageUp/PageDown 走同一份状态机。`value`、`min`、`max` 与 `step` 定义值域，
/// 范围外的初始值与每次修改都按步长量化并夹取。
///
/// `value` 是 `f64` 时组件持有本地状态；传 `Signal<f64>` 或 `Memo<f64>` 时
/// 外部读源是唯一权威，组件只经 `on_change` 提议新值。应用忽略提案时值收敛
/// 回外部值，不会漂移。`on_change_end` 每个指针手势最多调用一次；键盘与
/// 辅助技术写入是离散操作，每次实际改变后立即结束。
///
/// 单值滑块的 thumb 是辅助功能节点：`role="slider"`、可访问名称来自
/// `label`，并发布 `value`/`value-min`/`value-max`/`value-step`、
/// `orientation`、只读与禁用状态以及 `input` 动作。轨道容器承载指针会话
/// 与 press intent 的焦点代理，不进入辅助功能树。范围滑块见
/// [`RangeSlider`](super::RangeSlider)。
#[component(root = ::zenui_runtime)]
pub fn Slider(
    label: impl Into<String>,
    value: SliderValue,
    min: f64,
    max: f64,
    step: f64,
    on_change: SliderHandler,
    on_change_end: SliderCommitHandler,
    options: SliderOptions,
) -> MountResult<MountPlan> {
    let label = label.into();
    require_label(&label, "Slider")?;
    let range = ValueRange::new(min, max, step)
        .map_err(|_| zenui_runtime::MountError::Component("Slider"))?;
    mount_slider(SliderSpec {
        name: "Slider",
        label,
        mode: SliderMode::Single,
        range,
        value: ValueProp::Single(value),
        options,
        callbacks: Callbacks {
            on_change: ChangeCallback::Single(on_change),
            on_change_end: CommitCallback::Single(on_change_end),
        },
        thumb_labels: [String::new(), String::new()],
    })
}
