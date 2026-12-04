//! 动作组件公共入口测试的输入与快照辅助。

use zenui::prelude::*;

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
    set_test_time(runtime, time);
    runtime
        .dispatch_pointer(pointer(kind, 1, path))
        .expect("pointer turn");
}

/// 指针输入不再携带时间；测试在派发前把 runtime 假时钟设到同一时间线。
pub(super) fn set_test_time(runtime: &Runtime, millis: u64) {
    if let Some(clock) = runtime.fake_clock() {
        clock.set(std::time::Duration::from_millis(millis));
    }
}

pub(super) fn click_pointer(runtime: &mut Runtime, node: NodeId, time: u64) {
    mouse(runtime, PointerEventKind::Down, Some(hit(node)), time);
    mouse(runtime, PointerEventKind::Up, Some(hit(node)), time + 100);
}

pub(super) fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    runtime
        .presentation()
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

pub(super) fn repeat_key(runtime: &mut Runtime, node: NodeId, key: Key) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            key,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            true,
        ))
        .expect("repeat keydown");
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

pub(super) fn snapshot(runtime: &Runtime) -> zenui::presentation::PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

/// 元素是否显式选择在 RTL 中镜像。
pub(super) fn mirrors_rtl(element: &zenui::presentation::SnapshotElement) -> bool {
    element
        .styles()
        .iter()
        .any(|declaration| declaration.property() == zenui::style::Property::MirrorInRtl)
}
