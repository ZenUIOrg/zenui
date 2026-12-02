//! 相邻发布之间需要比较的属性变化。
//!
//! 数值属性用 `f64`，因此类型只实现 `PartialEq`；发布时已过滤非有限值。
//! ToggleState 是唯一的三态属性：勾选、按下与部分选中归约为同一组值。

use super::super::LiveRegion;

/// UIA ToggleState 的三态值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToggleValue {
    Off,
    On,
    Indeterminate,
}

/// 从发布节点的勾选与部分选中语义派生三态值。
pub(crate) fn toggle_value(
    checked: Option<bool>,
    indeterminate: Option<bool>,
) -> Option<ToggleValue> {
    let checked = checked?;
    Some(if indeterminate == Some(true) {
        ToggleValue::Indeterminate
    } else if checked {
        ToggleValue::On
    } else {
        ToggleValue::Off
    })
}

/// 一次发布对某个节点属性造成的变化。
#[derive(Debug, PartialEq)]
pub(crate) enum PropertyChange {
    Enabled {
        old: bool,
        new: bool,
    },
    /// `checked` 数据属性与类型化按下状态共用 UIA 的 ToggleState 属性。
    ToggleState {
        old: ToggleValue,
        new: ToggleValue,
    },
    Value {
        old: String,
        new: String,
    },
    /// 类型化 `selected` 状态。
    IsSelected {
        old: bool,
        new: bool,
    },
    /// 选择容器的 `multi-selectable` 声明。
    CanSelectMultiple {
        old: bool,
        new: bool,
    },
    /// 选择容器的 `required` 声明。
    IsSelectionRequired {
        old: bool,
        new: bool,
    },
    /// 字段的类型化 `invalid` 状态，按 UIA IsDataValidForForm 的正向语义比较。
    FormValidity {
        old: bool,
        new: bool,
    },
    /// 类型化 `expanded` 状态。
    ExpandCollapseState {
        old: bool,
        new: bool,
    },
    RangeValue {
        old: f64,
        new: f64,
    },
    RangeMinimum {
        old: f64,
        new: f64,
    },
    RangeMaximum {
        old: f64,
        new: f64,
    },
    RangeSmallChange {
        old: f64,
        new: f64,
    },
    RangeLargeChange {
        old: f64,
        new: f64,
    },
    RangeReadOnly {
        old: bool,
        new: bool,
    },
    /// 对话框已提交的 `modal` 状态；两侧都仍是对话框时才比较。
    IsModal {
        old: bool,
        new: bool,
    },
    /// 实时区域的播报优先级；`status` 与 `alert` 之间的角色变化。
    LiveSetting {
        old: LiveRegion,
        new: LiveRegion,
    },
    /// 滚动容器垂直偏移占最大偏移的百分比。
    VerticalScrollPercent {
        old: f64,
        new: f64,
    },
    /// 滚动容器水平偏移占最大偏移的百分比。
    HorizontalScrollPercent {
        old: f64,
        new: f64,
    },
    /// 垂直轴从不可滚动变为可滚动，或反向。
    VerticallyScrollable {
        old: bool,
        new: bool,
    },
    /// 水平轴从不可滚动变为可滚动，或反向。
    HorizontallyScrollable {
        old: bool,
        new: bool,
    },
}
