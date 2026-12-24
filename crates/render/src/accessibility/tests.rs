use std::collections::HashMap;

use zenui_presentation::{
    NodeId, NodeRef, PresentationKey, SnapshotAction, SnapshotActions, SnapshotAttr,
    SnapshotElement, SnapshotNode, SnapshotSemantics, SnapshotText, SnapshotValue,
};
use zenui_style::vocabulary::{AttrKey, ROLES, Role};

use super::builder::{
    accessible_name, collect_name_sources, control_type, described_help, live_region, live_text,
    relation_text,
};
use super::{ControlType, LiveRegion, RangeValue, range_value_of, role_control_type};

fn no_sources() -> HashMap<NodeId, String> {
    HashMap::new()
}

fn relation_target() -> NodeId {
    NodeId::mint(1, NodeRef::new(0, 2).expect("relation target"))
}

fn element(
    tag: &'static str,
    attrs: Vec<SnapshotAttr>,
    semantics: SnapshotSemantics,
) -> SnapshotElement {
    SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
        tag,
        attrs,
        None,
        semantics,
        Vec::new(),
    )
}

fn role_semantics(role: Role) -> SnapshotSemantics {
    SnapshotSemantics::default().with_role(role)
}

/// 手工构造的快照里残留的原始 `role` 属性；它不是语义来源。
fn stale_role_attr(name: &str) -> SnapshotAttr {
    SnapshotAttr::new("role", SnapshotValue::Text(name.to_owned()))
}

/// 每个已登记角色恰好对应一个 ControlType；新增角色必须同时更新这张表。
const ROLE_CONTROL_TYPES: &[(Role, ControlType)] = &[
    (Role::Presentation, ControlType::Group),
    (Role::None, ControlType::Group),
    (Role::Button, ControlType::Button),
    (Role::Checkbox, ControlType::CheckBox),
    (Role::Radio, ControlType::RadioButton),
    (Role::Switch, ControlType::Button),
    (Role::RadioGroup, ControlType::Group),
    (Role::Combobox, ControlType::ComboBox),
    (Role::Listbox, ControlType::List),
    (Role::Option, ControlType::ListItem),
    (Role::List, ControlType::List),
    (Role::ListItem, ControlType::ListItem),
    (Role::TabList, ControlType::Tab),
    (Role::Tab, ControlType::TabItem),
    (Role::TabPanel, ControlType::Pane),
    (Role::Dialog, ControlType::Pane),
    (Role::AlertDialog, ControlType::Pane),
    (Role::Tooltip, ControlType::ToolTip),
    (Role::ProgressBar, ControlType::ProgressBar),
    (Role::Meter, ControlType::ProgressBar),
    (Role::Slider, ControlType::Slider),
    (Role::SpinButton, ControlType::Spinner),
    (Role::Separator, ControlType::Separator),
    (Role::Group, ControlType::Group),
    (Role::Toolbar, ControlType::ToolBar),
    (Role::Text, ControlType::Text),
    (Role::TextBox, ControlType::Edit),
    (Role::Kbd, ControlType::Text),
    (Role::SearchBox, ControlType::Edit),
    (Role::Heading, ControlType::Text),
    (Role::Status, ControlType::StatusBar),
    (Role::Alert, ControlType::Pane),
    (Role::Tree, ControlType::Tree),
    (Role::TreeItem, ControlType::TreeItem),
    (Role::Table, ControlType::Table),
    (Role::Grid, ControlType::DataGrid),
    (Role::Row, ControlType::DataItem),
    (Role::Cell, ControlType::DataItem),
    (Role::GridCell, ControlType::DataItem),
    (Role::RowHeader, ControlType::HeaderItem),
    (Role::ColumnHeader, ControlType::HeaderItem),
    (Role::ScrollView, ControlType::Pane),
    (Role::Image, ControlType::Image),
    (Role::Link, ControlType::Hyperlink),
    (Role::MenuBar, ControlType::MenuBar),
    (Role::Menu, ControlType::Menu),
    (Role::MenuItem, ControlType::MenuItem),
    (Role::MenuItemCheckbox, ControlType::MenuItem),
    (Role::MenuItemRadio, ControlType::MenuItem),
    (Role::Navigation, ControlType::Group),
    (Role::Region, ControlType::Group),
    (Role::Main, ControlType::Group),
    (Role::Spacer, ControlType::Custom),
];

#[test]
fn every_registered_role_has_exactly_one_control_type() {
    for entry in ROLES {
        let role = entry.value();
        let expected = ROLE_CONTROL_TYPES
            .iter()
            .find(|(candidate, _)| *candidate == role)
            .map(|(_, control)| *control)
            .unwrap_or_else(|| panic!("role `{}` has no expected ControlType", entry.name()));
        assert_eq!(role_control_type(role), expected, "role `{}`", entry.name());
    }
    assert_eq!(
        ROLE_CONTROL_TYPES.len(),
        ROLES.len(),
        "the expected table covers every registered role exactly once"
    );
}

#[test]
fn intrinsic_tags_keep_their_control_types() {
    for (tag, expected) in [
        ("button", ControlType::Button),
        ("checkbox", ControlType::CheckBox),
        ("text-input", ControlType::Edit),
        ("icon", ControlType::Image),
        ("image", ControlType::Image),
        ("text", ControlType::Text),
        ("form", ControlType::Group),
        ("view", ControlType::Group),
    ] {
        let element = element(tag, Vec::new(), SnapshotSemantics::default());
        assert_eq!(control_type(&element), expected, "tag `{tag}`");
    }
    let unknown = element("canvas", Vec::new(), SnapshotSemantics::default());
    assert_eq!(control_type(&unknown), ControlType::Custom);
}

#[test]
fn an_explicit_typed_role_overrides_the_intrinsic_default() {
    let dialog = element("view", Vec::new(), role_semantics(Role::Dialog));
    assert_eq!(control_type(&dialog), ControlType::Pane);
    let toolbar = element("view", Vec::new(), role_semantics(Role::Toolbar));
    assert_eq!(control_type(&toolbar), ControlType::ToolBar);
    let heading = element("text", Vec::new(), role_semantics(Role::Heading));
    assert_eq!(control_type(&heading), ControlType::Text);
}

#[test]
fn hand_built_typed_roles_use_the_same_registry() {
    let dialog = element("view", Vec::new(), role_semantics(Role::Dialog));
    assert_eq!(control_type(&dialog), ControlType::Pane);
    let tree_item = element("view", Vec::new(), role_semantics(Role::TreeItem));
    assert_eq!(control_type(&tree_item), ControlType::TreeItem);
}

#[test]
fn a_raw_role_attribute_is_not_a_role_source() {
    let stale_view = element(
        "view",
        vec![stale_role_attr("dialog")],
        SnapshotSemantics::default(),
    );
    assert_eq!(
        control_type(&stale_view),
        ControlType::Group,
        "the attribute list carries no role semantics"
    );
    let stale_button = element(
        "button",
        vec![stale_role_attr("marquee")],
        SnapshotSemantics::default(),
    );
    assert_eq!(control_type(&stale_button), ControlType::Button);
}

#[test]
fn typed_semantics_ignore_a_stale_role_attr() {
    let element = element(
        "view",
        vec![stale_role_attr("tree")],
        role_semantics(Role::Dialog),
    );
    assert_eq!(control_type(&element), ControlType::Pane);
}

#[test]
fn spacer_roles_are_mapped_explicitly_even_though_the_tree_skips_them() {
    assert_eq!(role_control_type(Role::Spacer), ControlType::Custom);
    let spacer = element("view", Vec::new(), role_semantics(Role::Spacer));
    assert_eq!(spacer.semantics().role(), Some(Role::Spacer));
}

fn ranged_semantics(actions: SnapshotActions) -> SnapshotSemantics {
    let mut semantics = SnapshotSemantics::new(false, actions);
    for (key, text) in [
        (AttrKey::ValueMin, "0"),
        (AttrKey::ValueMax, "10"),
        (AttrKey::ValueStep, "1"),
    ] {
        semantics.apply_attr(key, &SnapshotValue::Text(String::from(text)));
    }
    semantics
}

fn value_attr(text: &str) -> SnapshotAttr {
    SnapshotAttr::new("value", SnapshotValue::Text(String::from(text)))
}

#[test]
fn range_value_requires_bounds_and_a_numeric_committed_value() {
    let mut actions = SnapshotActions::default();
    actions.insert(SnapshotAction::Input);
    let slider = element("view", vec![value_attr("5")], ranged_semantics(actions));
    let range = range_value_of(&slider).expect("a typed range");
    assert_eq!(range.value(), 5.0);
    assert_eq!(range.step(), Some(1.0));
    assert!(!range.read_only());

    let missing_max = {
        let mut semantics = SnapshotSemantics::new(false, SnapshotActions::default());
        semantics.apply_attr(AttrKey::ValueMin, &SnapshotValue::Text(String::from("0")));
        element("view", vec![value_attr("5")], semantics)
    };
    assert!(range_value_of(&missing_max).is_none());

    let non_numeric = element(
        "view",
        vec![value_attr("five")],
        ranged_semantics(SnapshotActions::default()),
    );
    assert!(range_value_of(&non_numeric).is_none());

    let text_input = element(
        "text-input",
        vec![value_attr("5")],
        ranged_semantics(SnapshotActions::default()),
    );
    assert!(
        range_value_of(&text_input).is_none(),
        "text inputs keep Value/TextPattern as their single value surface"
    );

    let no_input = element(
        "view",
        vec![value_attr("5")],
        ranged_semantics(SnapshotActions::default()),
    );
    assert!(
        range_value_of(&no_input).expect("read range").read_only(),
        "no input handler means a read-only range"
    );
}

#[test]
fn range_values_snap_to_the_step_origin_and_clamp() {
    let range = RangeValue::new(2.0, -1.0, 9.0, Some(2.0), false);
    // 原点是 min=-1：-1 + 2n。
    assert_eq!(range.snap(-1.0), Some(-1.0));
    assert_eq!(range.snap(1.0), Some(1.0));
    assert_eq!(range.snap(2.0), Some(3.0));
    assert_eq!(range.snap(9.0), Some(9.0));
    assert_eq!(range.snap(100.0), Some(9.0));
    assert_eq!(range.snap(-100.0), Some(-1.0));
    assert_eq!(range.snap(f64::NAN), None);
    assert_eq!(range.snap(f64::INFINITY), None);

    let continuous = RangeValue::new(0.0, 0.0, 1.0, None, false);
    assert_eq!(continuous.snap(0.25), Some(0.25));
    assert_eq!(continuous.small_change(), 0.0);
}

fn text_node(slot: u32, text: &str) -> SnapshotNode {
    SnapshotNode::Text(SnapshotText::new(
        PresentationKey::from_node(NodeRef::new(slot, 1).expect("test text node")),
        text.to_owned(),
    ))
}

fn text_element(slot: u32, text: &str) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(slot, 1).expect("test text element")),
        "text",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![text_node(slot + 1, text)],
    ))
}

fn element_with_children(
    tag: &'static str,
    semantics: SnapshotSemantics,
    children: Vec<SnapshotNode>,
) -> SnapshotElement {
    SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(0, 1).expect("test node")),
        tag,
        Vec::new(),
        None,
        semantics,
        children,
    )
}

#[test]
fn live_regions_follow_status_and_alert_roles() {
    assert_eq!(live_region(Some(Role::Status)), Some(LiveRegion::Polite));
    assert_eq!(live_region(Some(Role::Alert)), Some(LiveRegion::Assertive));
    assert_eq!(live_region(Some(Role::Dialog)), None);
    assert_eq!(live_region(None), None);
}

fn all_visible(element: &SnapshotElement) -> HashMap<NodeId, bool> {
    fn collect(node: &SnapshotNode, out: &mut HashMap<NodeId, bool>) {
        if let SnapshotNode::Element(el) = node {
            out.insert(el.id(), true);
            for child in el.children() {
                collect(child, out);
            }
        }
    }
    let mut out = HashMap::new();
    out.insert(element.id(), true);
    for child in element.children() {
        collect(child, &mut out);
    }
    out
}

#[test]
fn a_live_region_reads_descendant_text_and_falls_back_to_the_label() {
    let status = element_with_children(
        "view",
        role_semantics(Role::Status),
        vec![text_node(10, " Saved "), text_node(11, "2 items")],
    );
    let vis = all_visible(&status);
    assert_eq!(live_text(&status, &vis), "Saved 2 items");
    assert_eq!(
        accessible_name(&status, &no_sources(), &vis),
        "Saved 2 items"
    );

    let nested = element_with_children(
        "view",
        role_semantics(Role::Status),
        vec![text_element(20, "Nested status")],
    );
    let vis = all_visible(&nested);
    assert_eq!(
        accessible_name(&nested, &no_sources(), &vis),
        "Nested status",
        "live regions read descendant text, not only direct text children"
    );
    assert_eq!(live_text(&nested, &vis), "Nested status");

    let plain = element_with_children(
        "view",
        SnapshotSemantics::default(),
        vec![text_element(30, "nested")],
    );
    let vis = all_visible(&plain);
    assert_eq!(
        accessible_name(&plain, &no_sources(), &vis),
        "",
        "other roles keep the direct-text name rule"
    );

    let labelled = element_with_children(
        "view",
        role_semantics(Role::Alert).with_label("Error"),
        Vec::new(),
    );
    let vis = all_visible(&labelled);
    assert_eq!(live_text(&labelled, &vis), "Error");
    assert_eq!(accessible_name(&labelled, &no_sources(), &vis), "Error");

    let labelled_with_text = element_with_children(
        "view",
        role_semantics(Role::Alert).with_label("Error"),
        vec![text_node(40, "Connection lost")],
    );
    let vis = all_visible(&labelled_with_text);
    assert_eq!(
        live_text(&labelled_with_text, &vis),
        "Connection lost",
        "the announcement text is the content, not the name"
    );
    assert_eq!(
        accessible_name(&labelled_with_text, &no_sources(), &vis),
        "Error"
    );
}

#[test]
fn labelled_by_names_the_control_from_the_committed_target() {
    let target = relation_target();
    let mut semantics = SnapshotSemantics::default();
    semantics.apply_relation_node(AttrKey::LabelledBy, target);
    let control = element_with_children("text-input", semantics, vec![text_node(1, "value")]);
    let vis = all_visible(&control);
    let mut sources = HashMap::new();
    sources.insert(target, String::from("Email address"));
    assert_eq!(
        accessible_name(&control, &sources, &vis),
        "Email address",
        "the relation target names the control instead of its value text"
    );
    assert_eq!(
        accessible_name(&control, &no_sources(), &vis),
        "value",
        "an unresolved target falls back to the control's own text"
    );

    let mut labelled = SnapshotSemantics::default().with_label("Direct");
    labelled.apply_relation_node(AttrKey::LabelledBy, target);
    let direct = element_with_children("text-input", labelled, Vec::new());
    let vis = all_visible(&direct);
    assert_eq!(
        accessible_name(&direct, &sources, &vis),
        "Direct",
        "an own label wins over the relation"
    );
}

#[test]
fn described_by_supplies_help_text_from_the_committed_target() {
    let target = relation_target();
    let mut semantics = SnapshotSemantics::default();
    semantics.apply_relation_node(AttrKey::DescribedBy, target);
    let control = element_with_children("text-input", semantics, Vec::new());
    let mut sources = HashMap::new();
    sources.insert(target, String::from("We never share it."));
    assert_eq!(
        described_help(&control, &sources).as_deref(),
        Some("We never share it.")
    );
    assert_eq!(
        described_help(&control, &no_sources()),
        None,
        "an unresolved description publishes no help text"
    );

    let undescribed = element_with_children("text-input", SnapshotSemantics::default(), Vec::new());
    assert_eq!(described_help(&undescribed, &sources), None);
}

#[test]
fn name_sources_skip_nodes_that_are_not_in_the_committed_scene() {
    let element = element_with_children(
        "view",
        SnapshotSemantics::default().with_label("Hidden"),
        Vec::new(),
    );
    let id = element.id();
    let node = SnapshotNode::Element(element);
    let mut targets = std::collections::HashSet::new();
    targets.insert(id);
    let mut sources = HashMap::new();
    collect_name_sources(&node, &HashMap::new(), &targets, &mut sources);
    assert!(
        sources.is_empty(),
        "a closed overlay subtree supplies no name or description text"
    );

    let mut visible = HashMap::new();
    visible.insert(id, true);
    // 未被引用的节点不会触发关系文本收集（避免 O(N×depth) 文本拼接）。
    collect_name_sources(
        &node,
        &visible,
        &std::collections::HashSet::new(),
        &mut sources,
    );
    assert!(sources.is_empty());

    collect_name_sources(&node, &visible, &targets, &mut sources);
    assert_eq!(sources.get(&id).map(String::as_str), Some("Hidden"));
}

#[test]
fn relation_text_prefers_the_target_label_then_its_content() {
    let vis = HashMap::new();
    let labelled = element_with_children(
        "view",
        SnapshotSemantics::default().with_label("Caption"),
        Vec::new(),
    );
    assert_eq!(relation_text(&labelled, &vis).as_deref(), Some("Caption"));

    let content_child = text_element(2, "More");
    let child_id = match &content_child {
        SnapshotNode::Element(el) => el.id(),
        _ => unreachable!(),
    };
    let mut child_vis = HashMap::new();
    child_vis.insert(child_id, true);
    let content = element_with_children(
        "view",
        SnapshotSemantics::default(),
        vec![text_node(1, " Help "), content_child],
    );
    assert_eq!(
        relation_text(&content, &child_vis).as_deref(),
        Some("Help More"),
        "target content is joined like a live region's text"
    );

    let empty = element_with_children("view", SnapshotSemantics::default(), Vec::new());
    assert_eq!(relation_text(&empty, &vis), None);
}

#[test]
fn multi_target_relations_and_error_message_concatenate_names_and_descriptions() {
    let a = NodeId::mint(1, NodeRef::new(10, 1).expect("a"));
    let b = NodeId::mint(1, NodeRef::new(11, 1).expect("b"));
    let err = NodeId::mint(1, NodeRef::new(12, 1).expect("err"));
    let mut semantics =
        SnapshotSemantics::default().with_state(zenui_presentation::SnapshotState::Invalid, true);
    semantics.apply_relation_nodes(AttrKey::LabelledBy, &[a, b]);
    semantics.apply_relation_nodes(AttrKey::DescribedBy, &[a]);
    semantics.apply_relation_node(AttrKey::ErrorMessage, err);
    let control = element_with_children("text-input", semantics, Vec::new());
    let mut sources = HashMap::new();
    sources.insert(a, String::from("Email"));
    sources.insert(b, String::from("required"));
    sources.insert(err, String::from("Invalid address"));
    assert_eq!(
        accessible_name(&control, &sources, &HashMap::new()),
        "Email required"
    );
    assert_eq!(
        described_help(&control, &sources).as_deref(),
        Some("Email Invalid address")
    );
}
