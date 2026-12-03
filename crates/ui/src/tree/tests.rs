//! `Tree` 的纯数据单元测试：输入校验、前序扁平化、禁用传播与延迟状态行。
//!
//! 交互、辅助功能与滚动行为在 `zenui` 与 `zenui-test` 的公共入口目标中
//! 验证；这里只固定不依赖 runtime 的派生规则。

use std::collections::BTreeSet;

use zenui_runtime::MountError;

use super::controller::{VisibleRows, build, normalize_expanded};
use super::node::{TreeChildren, TreeNode};

fn build_tree(
    nodes: Vec<TreeNode>,
) -> (
    Vec<super::controller::NodeSlot>,
    std::collections::HashMap<String, usize>,
) {
    build(nodes, "Loading…", "Could not load children.").expect("valid tree")
}

fn sample() -> Vec<TreeNode> {
    vec![
        TreeNode::new("a", "A").children([
            TreeNode::new("a1", "A1").child(TreeNode::new("a1x", "A1x")),
            TreeNode::new("a2", "A2"),
        ]),
        TreeNode::new("b", "B"),
    ]
}

fn keys(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn expanded(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

fn labels(slots: &[super::controller::NodeSlot], rows: &VisibleRows) -> Vec<String> {
    rows.order
        .iter()
        .map(|node| slots[*node].label.clone())
        .collect()
}

#[test]
fn flattening_is_preorder_and_stops_at_collapsed_nodes() {
    let (slots, _) = build_tree(sample());

    let collapsed = VisibleRows::derive(&slots, &BTreeSet::new());
    assert_eq!(labels(&slots, &collapsed), ["A", "B"]);

    let first = VisibleRows::derive(&slots, &expanded(&["a"]));
    assert_eq!(labels(&slots, &first), ["A", "A1", "A2", "B"]);

    let deep = VisibleRows::derive(&slots, &expanded(&["a", "a1"]));
    assert_eq!(labels(&slots, &deep), ["A", "A1", "A1x", "A2", "B"]);

    // 子节点展开但父节点收起：后代仍然不可见，可见行只由整条祖先链决定。
    let hidden = VisibleRows::derive(&slots, &expanded(&["a1"]));
    assert_eq!(labels(&slots, &hidden), ["A", "B"]);
}

#[test]
fn levels_and_effective_disabled_follow_the_ancestor_chain() {
    let tree = vec![
        TreeNode::new("a", "A")
            .disabled(true)
            .child(TreeNode::new("a1", "A1").child(TreeNode::new("a1x", "A1x"))),
        TreeNode::new("b", "B").disabled(true),
        TreeNode::new("c", "C"),
    ];
    let (slots, index) = build_tree(tree);
    assert_eq!(slots[index["a"]].level, 1);
    assert_eq!(slots[index["a1"]].level, 2);
    assert_eq!(slots[index["a1x"]].level, 3);
    assert!(slots[index["a"]].disabled);
    assert!(
        slots[index["a1"]].disabled,
        "disabled propagates to children"
    );
    assert!(slots[index["a1x"]].disabled);
    assert!(slots[index["b"]].disabled);
    assert!(!slots[index["c"]].disabled);
}

#[test]
fn expansion_normalization_drops_duplicates_and_leaves() {
    let (slots, _) = build_tree(sample());
    let expandable: BTreeSet<String> = slots
        .iter()
        .filter(|slot| slot.has_children())
        .map(|slot| slot.key.clone())
        .collect();
    let normalized = normalize_expanded(keys(&["a", "a", "a2", "missing"]), &expandable);
    assert_eq!(normalized, expanded(&["a"]));
}

#[test]
fn invalid_inputs_are_rejected_before_mounting_rows() {
    let duplicate = vec![
        TreeNode::new("same", "First"),
        TreeNode::new("same", "Second"),
    ];
    assert!(matches!(
        build(duplicate, "Loading…", "Failed"),
        Err(MountError::Setup("tree node keys must be unique"))
    ));

    let empty_key = vec![TreeNode::new("  ", "Label")];
    assert!(matches!(
        build(empty_key, "Loading…", "Failed"),
        Err(MountError::Setup("a tree node key must not be empty"))
    ));

    let empty_label = vec![TreeNode::new("key", "  ")];
    assert!(matches!(
        build(empty_label, "Loading…", "Failed"),
        Err(MountError::Setup("a tree node label must not be empty"))
    ));

    let nested_duplicate =
        vec![TreeNode::new("root", "Root").child(TreeNode::new("root", "Again"))];
    assert!(matches!(
        build(nested_duplicate, "Loading…", "Failed"),
        Err(MountError::Setup("tree node keys must be unique"))
    ));
}

#[test]
fn lazy_status_rows_are_disabled_and_only_visible_when_expanded() {
    let nodes = vec![
        TreeNode::new("idle", "Idle").lazy(TreeChildren::Loading),
        TreeNode::new("failed", "Failed").lazy(TreeChildren::Failed("Boom".to_owned())),
        TreeNode::new("ready", "Ready").lazy(vec![TreeNode::new("child", "Child")]),
    ];
    let (slots, index) = build_tree(nodes);

    let idle = index["idle"];
    assert!(slots[idle].has_children(), "a loading node is expandable");
    let status = slots[idle].children[0];
    assert!(slots[status].is_status());
    assert!(slots[status].disabled);
    assert!(!slots[status].checkable);

    let collapsed = VisibleRows::derive(&slots, &BTreeSet::new());
    assert_eq!(labels(&slots, &collapsed), ["Idle", "Failed", "Ready"]);

    let loading = VisibleRows::derive(&slots, &expanded(&["idle"]));
    assert_eq!(
        labels(&slots, &loading),
        ["Idle", "Loading…", "Failed", "Ready"]
    );
    assert!(
        loading.set.contains(&status),
        "the status row is a visible row"
    );

    let failed = VisibleRows::derive(&slots, &expanded(&["failed"]));
    assert_eq!(labels(&slots, &failed), ["Idle", "Failed", "Boom", "Ready"]);

    let ready = VisibleRows::derive(&slots, &expanded(&["ready"]));
    assert_eq!(labels(&slots, &ready), ["Idle", "Failed", "Ready", "Child"]);
    assert!(!slots[index["ready"]].children.is_empty());
}

#[test]
fn deep_chains_build_and_flatten_without_recursion() {
    const DEPTH: usize = 3_000;
    let mut chain = TreeNode::new(format!("n{}", DEPTH - 1), format!("N{DEPTH}"));
    for index in (0..DEPTH - 1).rev() {
        chain = TreeNode::new(format!("n{index}"), format!("N{}", index + 1)).child(chain);
    }
    let (slots, _) = build_tree(vec![chain]);
    assert_eq!(slots.len(), DEPTH);
    assert_eq!(slots[DEPTH - 1].level as usize, DEPTH);

    let all: BTreeSet<String> = slots.iter().map(|slot| slot.key.clone()).collect();
    let rows = VisibleRows::derive(&slots, &all);
    assert_eq!(rows.order.len(), DEPTH);
    assert_eq!(rows.order[DEPTH - 1], DEPTH - 1);

    let none = VisibleRows::derive(&slots, &BTreeSet::new());
    assert_eq!(none.order, [0]);
}
