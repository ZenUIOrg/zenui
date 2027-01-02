//! 导航与折叠组件公共入口测试的输入与快照辅助。

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotElement, SnapshotNode};
use zenui::style::vocabulary::Role;

/// 所有合成命中都使用同一个逻辑矩形：几何不是这些用例的证据。
pub(super) const RECT: Rect = Rect::new(0.0, 0.0, 120.0, 40.0);

pub(super) fn hit(node: NodeId) -> HitPath {
    HitPath::new(vec![HitLevel::new(node, RECT)])
}

pub(super) fn pointer(kind: PointerEventKind, id: u32, path: Option<HitPath>) -> PointerInput {
    let mut input =
        PointerInput::new(kind, id, PointerType::Mouse, Point::new(10.0, 10.0)).with_hit_path(path);
    if matches!(kind, PointerEventKind::Down | PointerEventKind::Up) {
        input = input.with_button(Some(MouseButton::Primary)).with_buttons(
            if kind == PointerEventKind::Down {
                PointerButtons::new(true, false, false)
            } else {
                PointerButtons::NONE
            },
        );
    }
    input
}

pub(super) fn mouse(
    runtime: &mut Runtime,
    kind: PointerEventKind,
    path: Option<HitPath>,
    time: u64,
) {
    if let Some(clock) = runtime.fake_clock() {
        clock.set(std::time::Duration::from_millis(time));
    }
    runtime
        .dispatch_pointer(pointer(kind, 1, path))
        .expect("pointer turn");
}

pub(super) fn click_pointer(runtime: &mut Runtime, node: NodeId, time: u64) {
    mouse(runtime, PointerEventKind::Down, Some(hit(node)), time);
    mouse(runtime, PointerEventKind::Up, Some(hit(node)), time + 100);
}

pub(super) fn click_pointer_type(
    runtime: &mut Runtime,
    node: NodeId,
    pointer_type: PointerType,
    time: u64,
) {
    for (offset, kind) in [(0, PointerEventKind::Down), (50, PointerEventKind::Up)] {
        if let Some(clock) = runtime.fake_clock() {
            clock.set(std::time::Duration::from_millis(time + offset));
        }
        let input = PointerInput::new(kind, 1, pointer_type, Point::new(10.0, 10.0))
            .with_hit_path(Some(hit(node)))
            .with_button(Some(MouseButton::Primary))
            .with_buttons(if kind == PointerEventKind::Down {
                PointerButtons::new(true, false, false)
            } else {
                PointerButtons::NONE
            });
        runtime.dispatch_pointer(input).expect("pointer turn");
    }
}

pub(super) fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

pub(super) fn key_with(runtime: &mut Runtime, node: NodeId, key: Key, modifiers: Modifiers) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            key,
            Code::Other(0),
            modifiers,
            false,
        ))
        .expect("keydown turn");
}

pub(super) fn type_character(runtime: &mut Runtime, node: NodeId, character: char) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            Key::Character(character),
            Code::Key(character),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("typeahead turn");
}

pub(super) fn alt_key(runtime: &mut Runtime, target: NodeId, key: char) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            target,
            Key::Character(key),
            Code::Key(key),
            Modifiers::new(false, false, true, false),
            false,
        ))
        .expect("access-key turn");
}

pub(super) fn snapshot(runtime: &Runtime) -> PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

/// 按角色查找全部元素。
pub(super) fn by_role(snapshot: &PresentationSnapshot, role: Role) -> Vec<&SnapshotElement> {
    snapshot
        .elements()
        .filter(|element| element.semantics().role() == Some(role))
        .collect()
}

/// 按角色查找唯一元素。
pub(super) fn only_role(snapshot: &PresentationSnapshot, role: Role) -> &SnapshotElement {
    let matches = by_role(snapshot, role);
    assert_eq!(matches.len(), 1, "expected exactly one {role:?} element");
    matches[0]
}

/// 按角色与名称查找唯一元素。
pub(super) fn role_label<'a>(
    snapshot: &'a PresentationSnapshot,
    role: Role,
    label: &str,
) -> &'a SnapshotElement {
    let matches: Vec<&SnapshotElement> = by_role(snapshot, role)
        .into_iter()
        .filter(|element| element.label() == Some(label))
        .collect();
    assert_eq!(
        matches.len(),
        1,
        "expected exactly one {role:?} labelled `{label}`"
    );
    matches[0]
}

/// 递归收集元素下所有文本节点。
pub(super) fn texts(element: &SnapshotElement) -> Vec<String> {
    fn walk(node: &SnapshotNode, texts: &mut Vec<String>) {
        match node {
            SnapshotNode::Text(text) => texts.push(text.text().to_owned()),
            SnapshotNode::Element(element) => {
                for child in element.children() {
                    walk(child, texts);
                }
            }
        }
    }
    let mut texts = Vec::new();
    for child in element.children() {
        walk(child, &mut texts);
    }
    texts
}

/// 元素语义中是否声明了某个三态状态。
pub(super) fn state(element: &SnapshotElement, state: SnapshotState) -> Option<bool> {
    element.semantics().state(state)
}

/// 元素是否显式选择在 RTL 中镜像。
pub(super) fn mirrors_rtl(element: &SnapshotElement) -> bool {
    crate::cascade_probe::mirrors_rtl(element)
}

/// 直接子图标叶的已提交名称。
pub(super) fn child_icon_name(element: &SnapshotElement) -> Option<String> {
    element.children().find_map(|child| {
        let icon = child
            .as_element()
            .filter(|element| element.tag() == "icon")?;
        icon.attr("glyph")
            .and_then(SnapshotAttr::as_icon)
            .and_then(|glyph| glyph.name())
            .or_else(|| icon.attr("name").and_then(SnapshotAttr::as_text))
            .map(str::to_owned)
    })
}

/// `tab-index` 的已提交布尔值。
pub(super) fn tab_stop(element: &SnapshotElement) -> Option<bool> {
    element.attr("tab-index").and_then(SnapshotAttr::as_bool)
}
