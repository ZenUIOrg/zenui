use std::sync::Arc;

use super::{
    Appearance, NodeId, NodeRef, PresentationKey, PresentationSnapshot, SnapshotAction,
    SnapshotActions, SnapshotAttr, SnapshotChildren, SnapshotElement, SnapshotElementParts,
    SnapshotNode, SnapshotSemantics, SnapshotText, SnapshotValue,
};

fn element(semantics: SnapshotSemantics) -> SnapshotElement {
    element_with_attrs(semantics, Vec::new())
}

fn element_with_attrs(semantics: SnapshotSemantics, attrs: Vec<SnapshotAttr>) -> SnapshotElement {
    SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
        "view",
        attrs,
        None,
        semantics,
        Vec::new(),
    )
}

fn text_input(value: &str, selection: Option<(usize, usize)>) -> SnapshotElement {
    SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
        "view",
        vec![SnapshotAttr {
            name: "value",
            value: SnapshotValue::Text(value.to_owned()),
        }],
        Some(super::TextEditState::new(0, 0, selection, None, None)),
        SnapshotSemantics::default(),
        Vec::new(),
    )
}

#[test]
fn selected_text_slices_by_character_and_rejects_folded_ranges() {
    let element = text_input("a你好🙂z", Some((1, 4)));
    assert_eq!(element.selected_text().as_deref(), Some("你好🙂"));
    assert_eq!(text_input("abc", Some((1, 1))).selected_text(), None);
    assert_eq!(text_input("abc", None).selected_text(), None);
    assert_eq!(text_input("abc", Some((9, 12))).selected_text(), None);
}

#[test]
fn access_key_reads_only_a_single_character_data_attribute() {
    let access = |value: &str| {
        element_with_attrs(
            SnapshotSemantics::default(),
            vec![SnapshotAttr::new(
                "access-key",
                SnapshotValue::Text(value.to_owned()),
            )],
        )
        .access_key()
    };
    assert_eq!(access("s"), Some('s'));
    assert_eq!(access("  S "), Some('S'));
    assert_eq!(access("save"), None);
    assert_eq!(access(""), None);
    assert_eq!(element(SnapshotSemantics::default()).access_key(), None);
}

#[test]
fn action_sets_compose_and_iterate_in_a_fixed_order() {
    let mut actions = SnapshotActions::default();
    assert!(actions.is_empty());
    actions.insert(SnapshotAction::Input);
    actions.insert(SnapshotAction::Click);
    assert!(!actions.is_empty());
    assert!(actions.contains(SnapshotAction::Click));
    assert!(actions.contains(SnapshotAction::Input));
    assert!(!actions.contains(SnapshotAction::Change));
    assert_eq!(
        actions.iter().collect::<Vec<_>>(),
        vec![SnapshotAction::Click, SnapshotAction::Input]
    );
}

#[test]
fn snapshot_equality_includes_the_semantic_projection() {
    let plain = element(SnapshotSemantics::new(false, SnapshotActions::default()));
    let same = element(SnapshotSemantics::new(false, SnapshotActions::default()));
    let focusable = element(SnapshotSemantics::new(true, SnapshotActions::default()));
    let mut actions = SnapshotActions::default();
    actions.insert(SnapshotAction::Click);
    let clickable = element(SnapshotSemantics::new(true, actions));

    assert_eq!(plain, same, "identical projections stay equal");
    assert_ne!(plain, focusable, "focusability contributes to equality");
    assert_ne!(
        focusable, clickable,
        "mounted actions contribute to equality"
    );
}

#[test]
fn toggle_state_prefers_checked_and_falls_back_to_pressed() {
    use super::SnapshotState;

    let plain = element(SnapshotSemantics::default());
    assert_eq!(plain.toggle_state(), None);
    let pressed = element(SnapshotSemantics::default().with_state(SnapshotState::Pressed, true));
    assert_eq!(pressed.toggle_state(), Some(true));
    assert!(pressed.pressed());
    let checked = element_with_attrs(
        SnapshotSemantics::default().with_state(SnapshotState::Pressed, true),
        vec![SnapshotAttr {
            name: "checked",
            value: SnapshotValue::Bool(false),
        }],
    );
    assert_eq!(
        checked.toggle_state(),
        Some(false),
        "checked wins over pressed"
    );
    let typed = element(SnapshotSemantics::default().with_state(SnapshotState::Checked, true));
    assert_eq!(
        typed.toggle_state(),
        Some(true),
        "a typed checked state is a toggle value without a data attribute"
    );
}

fn text_node(slot: u32, text: &str) -> SnapshotNode {
    SnapshotNode::Text(SnapshotText::new(
        PresentationKey::from_node(NodeRef::new(slot, 1).expect("test node")),
        text.to_owned(),
    ))
}

fn snapshot(revision: u64, text: &str) -> PresentationSnapshot {
    PresentationSnapshot::new(
        vec![text_node(0, text)],
        None,
        Appearance::Light,
        Vec::new(),
        revision,
    )
}

#[test]
fn snapshots_with_the_same_revision_and_content_are_equal() {
    let first = snapshot(7, "same");
    assert_eq!(first, first.clone(), "clones share the published root");
    assert_eq!(
        first,
        snapshot(7, "same"),
        "equal revisions compare content"
    );
}

#[test]
fn a_different_revision_is_not_equal_even_with_equal_content() {
    assert_ne!(
        snapshot(7, "same"),
        snapshot(8, "same"),
        "revision alone decides inequality before any deep comparison"
    );
}

#[test]
fn equal_revisions_still_compare_content_defensively() {
    assert_ne!(
        snapshot(7, "left"),
        snapshot(7, "right"),
        "independent roots at one revision cannot be assumed equal"
    );
}

#[test]
fn snapshot_node_headers_stay_inside_the_layout_budget() {
    let header = std::mem::size_of::<SnapshotNode>();
    assert!(
        (64..=96).contains(&header),
        "snapshot node header must stay within 64–96 B, got {header}"
    );
    assert!(
        std::mem::size_of::<SnapshotElement>() <= header,
        "the element variant defines the header size"
    );
    assert_eq!(std::mem::size_of::<SnapshotText>(), 24);
}

#[test]
fn child_sequences_iterate_in_order_and_count_every_node() {
    let children = vec![
        SnapshotNode::Text(SnapshotText::new(
            PresentationKey::from_node(NodeRef::new(10, 1).expect("node")),
            String::from("left"),
        )),
        SnapshotNode::Element(SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(11, 1).expect("node")),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(
                PresentationKey::from_node(NodeRef::new(12, 1).expect("node")),
                String::from("nested"),
            ))],
        )),
    ];
    let element = SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(13, 1).expect("node")),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        children.clone(),
    );
    assert_eq!(element.child_count(), 2);
    assert_eq!(
        element
            .children()
            .map(SnapshotNode::key)
            .collect::<Vec<_>>(),
        children.iter().map(SnapshotNode::key).collect::<Vec<_>>()
    );
    assert_eq!(element.text(), "left");
    assert!(!element.children_sequence().is_empty());
    assert_eq!(SnapshotChildren::default().len(), 0);
    assert_eq!(SnapshotChildren::default().iter().count(), 0);
}

#[test]
fn rebuilding_a_child_sequence_shares_every_unaffected_chunk() {
    let handles: Vec<Arc<SnapshotNode>> = (0..40)
        .map(|slot| Arc::new(text_node(slot + 10, &format!("t{slot}"))))
        .collect();
    let first = SnapshotChildren::rebuild(None, handles.clone());
    let mut changed = handles.clone();
    let key = PresentationKey::from_node(NodeRef::new(99, 1).expect("node"));
    changed[20] = Arc::new(SnapshotNode::Text(SnapshotText::new(
        key,
        String::from("changed"),
    )));
    let second = SnapshotChildren::rebuild(Some(&first), changed);
    assert_eq!(second.len(), first.len());
    let old_chunks = first.chunks.as_deref().expect("chunked children");
    let new_chunks = second.chunks.as_deref().expect("chunked children");
    let old_chunks = old_chunks.as_slice();
    let new_chunks = new_chunks.as_slice();
    assert!(Arc::ptr_eq(&old_chunks[0], &new_chunks[0]));
    assert!(!Arc::ptr_eq(&old_chunks[1], &new_chunks[1]));
    assert!(Arc::ptr_eq(&old_chunks[2], &new_chunks[2]));
    assert_eq!(second.iter().nth(20).map(SnapshotNode::key), Some(key));
    assert_eq!(
        second.iter().nth(19).map(SnapshotNode::key),
        Some(handles[19].key())
    );

    // 同一批句柄再次装配：整段序列（含外层数组）共享。
    let again = SnapshotChildren::rebuild(Some(&first), handles);
    assert_eq!(again, first);
    assert!(matches!((&again.chunks, &first.chunks), (Some(a), Some(b)) if Arc::ptr_eq(a, b)));
}

#[test]
fn an_element_reuses_its_previous_node_when_payload_and_children_match() {
    let old = SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(1, 1).expect("node")),
        "view",
        vec![SnapshotAttr {
            name: "role",
            value: SnapshotValue::Text(String::from("main")),
        }],
        None,
        SnapshotSemantics::default(),
        vec![text_node(2, "child")],
    );
    let parts = SnapshotElementParts::new(
        old.id(),
        "view",
        vec![SnapshotAttr {
            name: "role",
            value: SnapshotValue::Text(String::from("main")),
        }],
        None,
        SnapshotSemantics::default(),
    );
    let children = old.children_sequence().clone();
    assert!(SnapshotElement::rebuilt(&old, parts, children).is_none());

    let changed_parts = SnapshotElementParts::new(
        old.id(),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
    );
    let rebuilt = SnapshotElement::rebuilt(&old, changed_parts, SnapshotChildren::default());
    assert!(rebuilt.is_some(), "a payload change produces a new element");
    assert_ne!(rebuilt.unwrap(), old);
}

#[test]
fn node_ref_and_presentation_key_round_trip() {
    let node = NodeRef::new(7, 3).expect("nonzero generation");
    assert_eq!(node.slot(), 7);
    assert_eq!(node.generation(), 3);
    assert_eq!(NodeRef::from_raw(node.raw()), Some(node));
    assert_eq!(NodeRef::new(0, 0), None);

    let key = PresentationKey::from_node(node);
    assert_eq!(key.raw(), node.raw());
}

#[test]
fn typed_semantics_project_registered_attributes() {
    use zenui_style::vocabulary::{AttrKey, Role};

    use super::{SnapshotOrientation, SnapshotState};

    let mut semantics = SnapshotSemantics::new(true, SnapshotActions::default())
        .with_role(Role::Dialog)
        .with_label("dialog-label");
    semantics.apply_attr(AttrKey::Checked, &SnapshotValue::Bool(false));
    semantics.apply_attr(AttrKey::Pressed, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Highlighted, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Indeterminate, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Selected, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::MultiSelectable, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Expanded, &SnapshotValue::Bool(false));
    semantics.apply_attr(AttrKey::ReadOnly, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Required, &SnapshotValue::Bool(true));
    semantics.apply_attr(
        AttrKey::Orientation,
        &SnapshotValue::Text(String::from("vertical")),
    );
    semantics.apply_attr(AttrKey::Level, &SnapshotValue::Text(String::from("3")));
    semantics.apply_attr(
        AttrKey::ValueMin,
        &SnapshotValue::Text(String::from("-5.5")),
    );
    semantics.apply_attr(AttrKey::ValueMax, &SnapshotValue::Text(String::from("10")));
    semantics.apply_attr(
        AttrKey::ValueStep,
        &SnapshotValue::Text(String::from("0.5")),
    );
    let title = super::NodeId::mint(1, super::NodeRef::new(4, 1).expect("title node"));
    let body = super::NodeId::mint(1, super::NodeRef::new(5, 1).expect("body node"));
    semantics.apply_relation_node(AttrKey::LabelledBy, title);
    semantics.apply_relation_node(AttrKey::Controls, body);

    assert_eq!(semantics.role(), Some(Role::Dialog));
    assert_eq!(semantics.label(), Some("dialog-label"));
    assert_eq!(semantics.state(SnapshotState::Checked), Some(false));
    assert_eq!(semantics.state(SnapshotState::Pressed), Some(true));
    assert_eq!(semantics.state(SnapshotState::Highlighted), Some(true));
    assert_eq!(semantics.state(SnapshotState::Indeterminate), Some(true));
    assert_eq!(semantics.state(SnapshotState::Selected), Some(true));
    assert_eq!(semantics.state(SnapshotState::MultiSelectable), Some(true));
    assert_eq!(semantics.state(SnapshotState::Expanded), Some(false));
    assert_eq!(semantics.state(SnapshotState::ReadOnly), Some(true));
    assert_eq!(semantics.state(SnapshotState::Required), Some(true));
    assert_eq!(semantics.state(SnapshotState::Invalid), None);
    assert_eq!(semantics.orientation(), Some(SnapshotOrientation::Vertical));
    assert_eq!(semantics.level(), Some(3));
    let range = semantics.value_range().expect("typed range");
    assert_eq!(range.min(), Some(-5.5));
    assert_eq!(range.max(), Some(10.0));
    assert_eq!(range.step(), Some(0.5));
    // 文本关系没有身份含义：即使直接调用投影也不会产生关系目标。
    semantics.apply_attr(
        AttrKey::DescribedBy,
        &SnapshotValue::Text(String::from("legacy")),
    );
    let relations = semantics.relations().expect("typed relations");
    assert_eq!(relations.labelled_by(), Some(title));
    assert_eq!(relations.labelled_by_all(), &[title]);
    assert_eq!(relations.controls(), Some(body));
    assert_eq!(relations.controls_all(), &[body]);
    assert_eq!(relations.described_by(), None);
    assert!(semantics.actions().is_empty());

    // 扩展 WAI-ARIA 属性、多目标关系与 `<overlay open>` 的 data-open/data-closed 投影。
    semantics.apply_attr(AttrKey::AriaDisabled, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::AriaHidden, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Busy, &SnapshotValue::Bool(true));
    semantics.apply_attr(AttrKey::Atomic, &SnapshotValue::Bool(true));
    semantics.apply_attr(
        AttrKey::HasPopup,
        &SnapshotValue::Text(String::from("menu")),
    );
    semantics.apply_attr(AttrKey::Current, &SnapshotValue::Text(String::from("page")));
    semantics.apply_attr(AttrKey::Live, &SnapshotValue::Text(String::from("polite")));
    semantics.apply_attr(
        AttrKey::Modal,
        &SnapshotValue::Text(String::from("trap-focus")),
    );
    semantics.apply_attr(AttrKey::PosInSet, &SnapshotValue::Text(String::from("2")));
    semantics.apply_attr(AttrKey::SetSize, &SnapshotValue::Text(String::from("-1")));
    semantics.apply_relation_nodes(AttrKey::LabelledBy, &[title, body]);
    semantics.apply_relation_node(AttrKey::ErrorMessage, body);
    assert_eq!(semantics.has_popup(), Some("menu"));
    assert_eq!(semantics.current(), Some("page"));
    assert_eq!(semantics.live(), Some(super::SnapshotLive::Polite));
    assert_eq!(
        semantics.modal_mode(),
        Some(super::SnapshotModalMode::TrapFocus)
    );
    assert_eq!(semantics.pos_in_set(), Some(2));
    assert_eq!(semantics.set_size(), Some(-1));
    assert_eq!(
        semantics.relations().unwrap().labelled_by_all(),
        &[title, body]
    );
    assert_eq!(semantics.relations().unwrap().error_message(), Some(body));

    let open_overlay = SnapshotElement::new(
        super::NodeId::mint(1, super::NodeRef::new(9, 1).expect("overlay node")),
        "overlay",
        vec![SnapshotAttr::new("open", SnapshotValue::Bool(true))],
        None,
        SnapshotSemantics::default(),
        Vec::new(),
    );
    let mut projected = Vec::new();
    open_overlay.for_each_projected_css_attr(|k, v| projected.push((k, v.to_owned())));
    assert!(projected.contains(&("data-open", String::new())));
    assert!(projected.contains(&("data-state", String::from("open"))));
}

#[test]
fn malformed_semantic_text_produces_no_typed_value_and_no_role_path() {
    use zenui_style::vocabulary::AttrKey;

    use super::SnapshotOrientation;

    let mut semantics = SnapshotSemantics::default();
    // 角色只来自类型化 `Role` 绑定；文本属性不是角色来源。
    semantics.apply_attr(AttrKey::Role, &SnapshotValue::Text(String::from("marquee")));
    semantics.apply_attr(
        AttrKey::Orientation,
        &SnapshotValue::Text(String::from("diagonal")),
    );
    semantics.apply_attr(AttrKey::Level, &SnapshotValue::Text(String::from("0")));
    semantics.apply_attr(AttrKey::ValueMin, &SnapshotValue::Text(String::from("NaN")));
    semantics.apply_attr(AttrKey::ValueStep, &SnapshotValue::Text(String::from("0")));
    semantics.apply_attr(AttrKey::Pressed, &SnapshotValue::Text(String::from("true")));

    assert_eq!(semantics.role(), None);
    assert_eq!(semantics.orientation(), None);
    assert_eq!(semantics.level(), None);
    assert_eq!(semantics.value_range(), None);
    assert_eq!(
        semantics.state(super::SnapshotState::Pressed),
        None,
        "a non-boolean value is not a typed state"
    );
    assert_eq!(semantics, SnapshotSemantics::default());
    assert_eq!(
        semantics.orientation(),
        None::<SnapshotOrientation>,
        "no fallback orientation"
    );
}

#[test]
fn snapshot_equality_includes_typed_semantics() {
    use zenui_style::vocabulary::AttrKey;

    use super::SnapshotState;

    let plain = element(SnapshotSemantics::default());
    let selected = {
        let mut semantics = SnapshotSemantics::new(false, SnapshotActions::default());
        semantics.apply_attr(AttrKey::Selected, &SnapshotValue::Bool(true));
        element(semantics)
    };
    assert_ne!(plain, selected, "a typed state change is a payload change");
    assert_ne!(
        plain,
        element(SnapshotSemantics::default().with_label("name")),
        "a typed label is a payload change"
    );
    let mut same = SnapshotSemantics::new(false, SnapshotActions::default());
    same.apply_attr(AttrKey::Selected, &SnapshotValue::Bool(true));
    assert_eq!(selected, element(same));
    assert_eq!(
        SnapshotSemantics::new(false, SnapshotActions::default()).state(SnapshotState::Selected),
        None
    );
}

#[test]
fn value_range_equality_is_bitwise_for_nan_and_signed_zero() {
    use super::SnapshotValueRange;

    let nan = SnapshotValueRange::new(Some(f64::NAN), None);
    assert_eq!(nan, nan.clone(), "NaN compares equal to its own bits");
    assert_ne!(
        SnapshotValueRange::new(Some(0.0), None),
        SnapshotValueRange::new(Some(-0.0), None),
        "signed zero is a different bit pattern"
    );
    assert_eq!(
        SnapshotValueRange::new(None, Some(1.5)),
        SnapshotValueRange::new(None, Some(1.5))
    );
}

#[test]
fn presentation_delta_detects_style_set_and_inline_decl_changes() {
    use super::PresentationDelta;
    use zenui_style::cascade::{CapabilityMatrix, Compose, ComposeInput, InlineDecl};

    let base_el = element(SnapshotSemantics::default());
    let key = base_el.key();
    let base_snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(base_el.clone())],
        None,
        Appearance::Light,
        Vec::new(),
        1,
    );

    let decls = InlineDecl::parse_css("padding: 8px", CapabilityMatrix::CURRENT).expect("parse");
    let set = Compose::run(ComposeInput::new().with_inline_decls(decls.clone())).expect("compose");
    let with_set_snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(base_el.clone().with_style_set(set))],
        None,
        Appearance::Light,
        Vec::new(),
        2,
    );
    let delta_set = PresentationDelta::between(&base_snap, &with_set_snap).expect("delta");
    assert!(
        delta_set.changed().contains(&key),
        "style_set change must appear in PresentationDelta::changed"
    );

    let with_inline_snap = PresentationSnapshot::new(
        vec![SnapshotNode::Element(base_el.with_inline_decls(decls))],
        None,
        Appearance::Light,
        Vec::new(),
        3,
    );
    let delta_inline = PresentationDelta::between(&base_snap, &with_inline_snap).expect("delta");
    assert!(
        delta_inline.changed().contains(&key),
        "dynamic inline_decls change must appear in PresentationDelta::changed"
    );
}
