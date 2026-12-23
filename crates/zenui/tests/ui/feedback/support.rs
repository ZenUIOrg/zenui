//! 反馈与展示组件公共入口测试的快照辅助。

use zenui::prelude::*;
use zenui::style::Length;
use zenui::style::cascade::{BuiltinAnimationVal, ComputedStyle, LengthPercentage};

pub(super) fn snapshot(runtime: &Runtime) -> PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

pub(super) fn element<'a>(snapshot: &'a PresentationSnapshot, label: &str) -> &'a SnapshotElement {
    snapshot
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
}

pub(super) fn children(element: &SnapshotElement) -> Vec<&SnapshotElement> {
    element
        .children()
        .filter_map(|child| match child {
            SnapshotNode::Element(element) => Some(element),
            SnapshotNode::Text(_) => None,
        })
        .collect()
}

/// 第一个直接文本子节点的文本。
pub(super) fn direct_text(element: &SnapshotElement) -> Option<String> {
    element.children().find_map(|child| match child {
        SnapshotNode::Text(text) => Some(text.text().to_owned()),
        SnapshotNode::Element(_) => None,
    })
}

pub(super) fn resolved(element: &SnapshotElement) -> ComputedStyle {
    crate::cascade_probe::resolve(element)
}

pub(super) fn width(element: &SnapshotElement) -> Option<Length> {
    crate::cascade_probe::size_length(resolved(element).layout.width)
}

pub(super) fn height(element: &SnapshotElement) -> Option<Length> {
    crate::cascade_probe::size_length(resolved(element).layout.height)
}

pub(super) fn bg(element: &SnapshotElement) -> [u8; 4] {
    resolved(element).paint.background_color.0
}

pub(super) fn text_color(element: &SnapshotElement) -> [u8; 4] {
    resolved(element).text.color.0
}

pub(super) fn radius_px(element: &SnapshotElement) -> f32 {
    match resolved(element).paint.border_radius.top_left {
        LengthPercentage::Px(px) => px.to_f32_px(),
        LengthPercentage::Percent(p) => p.to_f64_percent() as f32,
        LengthPercentage::Calc { px, .. } => px.to_f32_px(),
        LengthPercentage::Math(_) => 0.0,
    }
}

pub(super) fn animation(element: &SnapshotElement) -> BuiltinAnimationVal {
    crate::cascade_probe::loop_animation(element)
}

pub(super) fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    element(&snapshot(runtime), label).id()
}
