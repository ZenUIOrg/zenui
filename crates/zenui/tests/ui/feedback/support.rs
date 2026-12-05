//! 反馈与展示组件公共入口测试的快照辅助。

use zenui::prelude::*;
use zenui::style::{LoopAnimation, Property, StyleValue};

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

/// 基础条件下的类型化样式值；后者（inline）覆盖前者。
pub(super) fn style(element: &SnapshotElement, property: Property) -> Option<StyleValue> {
    element
        .styles()
        .iter()
        .rev()
        .find(|declaration| {
            declaration.property() == property && declaration.condition() == Condition::BASE
        })
        .map(|declaration| declaration.value())
}

pub(super) fn width(element: &SnapshotElement) -> Option<Length> {
    match style(element, Property::Width)? {
        StyleValue::Length(length) => Some(length),
        _ => None,
    }
}

pub(super) fn animation(element: &SnapshotElement) -> Option<LoopAnimation> {
    match style(element, Property::Animation)? {
        StyleValue::Animation(animation) => Some(animation),
        _ => None,
    }
}

pub(super) fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    element(&snapshot(runtime), label).id()
}
