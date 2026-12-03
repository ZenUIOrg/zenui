//! `Tree` 的纯数据单元测试：输入校验、前序扁平化与禁用传播。
//!
//! 交互、辅助功能与滚动行为在 `zenui` 与 `zenui-test` 的公共入口目标中
//! 验证；这里只固定不依赖 runtime 的派生规则。

use std::collections::BTreeSet;

use zenui_runtime::MountError;

use super::controller::{VisibleRows, build, normalize_expanded};
use super::node::TreeNode;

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
    let (slots, _) = build(sample()).expect("valid tree");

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
    let (slots, index) = build(tree).expect("valid tree");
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
    let (slots, _) = build(sample()).expect("valid tree");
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
        build(duplicate),
        Err(MountError::Setup("tree node keys must be unique"))
    ));

    let empty_key = vec![TreeNode::new("  ", "Label")];
    assert!(matches!(
        build(empty_key),
        Err(MountError::Setup("a tree node key must not be empty"))
    ));

    let empty_label = vec![TreeNode::new("key", "  ")];
    assert!(matches!(
        build(empty_label),
        Err(MountError::Setup("a tree node label must not be empty"))
    ));

    let nested_duplicate =
        vec![TreeNode::new("root", "Root").child(TreeNode::new("root", "Again"))];
    assert!(matches!(
        build(nested_duplicate),
        Err(MountError::Setup("tree node keys must be unique"))
    ));
}

#[test]
fn deep_chains_build_and_flatten_without_recursion() {
    const DEPTH: usize = 3_000;
    let mut chain = TreeNode::new(format!("n{}", DEPTH - 1), format!("N{DEPTH}"));
    for index in (0..DEPTH - 1).rev() {
        chain = TreeNode::new(format!("n{index}"), format!("N{}", index + 1)).child(chain);
    }
    let (slots, _) = build(vec![chain]).expect("valid deep chain");
    assert_eq!(slots.len(), DEPTH);
    assert_eq!(slots[DEPTH - 1].level as usize, DEPTH);

    let all: BTreeSet<String> = slots.iter().map(|slot| slot.key.clone()).collect();
    let rows = VisibleRows::derive(&slots, &all);
    assert_eq!(rows.order.len(), DEPTH);
    assert_eq!(rows.order[DEPTH - 1], DEPTH - 1);

    let none = VisibleRows::derive(&slots, &BTreeSet::new());
    assert_eq!(none.order, [0]);
}
