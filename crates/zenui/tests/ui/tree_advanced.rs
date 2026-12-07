//! `Tree` 高级矩阵：多选、勾选三态、延迟子节点与折叠剪枝。
//!
//! 用例只经 `zenui::ui` 挂载组件，用 runtime 的公开输入入口驱动指针、
//! 键盘与辅助技术写入；断言读取已提交快照的角色、名称与状态。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{PresentationSnapshot, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::{Tree, TreeChildren, TreeExpansion, TreeNode, TreeOptions, TreeSelection};

fn options() -> TreeOptions {
    TreeOptions::default()
        .row_height(px(24.0))
        .max_height(px(240.0))
}

fn multi_options() -> TreeOptions {
    options().multiple(true)
}

fn snapshot(runtime: &Runtime) -> PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    snapshot(runtime)
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn role_id(runtime: &Runtime, label: &str, role: Role) -> NodeId {
    snapshot(runtime)
        .elements()
        .find(|element| element.label() == Some(label) && element.semantics().role() == Some(role))
        .unwrap_or_else(|| panic!("`{label}` with role {role:?}"))
        .id()
}

fn key(runtime: &mut Runtime, node: NodeId, key: Key) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            key,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            false,
        ))
        .expect("keydown turn");
}

fn click_with(runtime: &mut Runtime, node: NodeId, modifiers: Modifiers) {
    runtime
        .dispatch_intent(Intent::click_detailed(
            node,
            None,
            None,
            1,
            Some(PointerType::Mouse),
            modifiers,
        ))
        .expect("modified click turn");
}

fn ctrl() -> Modifiers {
    Modifiers::new(false, true, false, false)
}

fn shift() -> Modifiers {
    Modifiers::new(true, false, false, false)
}

fn flat_nodes() -> Vec<TreeNode> {
    vec![
        TreeNode::new("a", "Alpha"),
        TreeNode::new("b", "Bravo"),
        TreeNode::new("c", "Charlie"),
    ]
}

fn selected(runtime: &Runtime, label: &str) -> Option<bool> {
    snapshot(runtime)
        .find_label(label)
        .expect(label)
        .semantics()
        .state(SnapshotState::Selected)
}

#[test]
fn multi_selection_follows_ctrl_toggle_shift_range_and_select_all() {
    let select_log = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let select_log = Rc::clone(&select_log);
            move || {
                view! {
                    <Tree
                        nodes={flat_nodes()}
                        expanded={TreeExpansion::default()}
                        selected={TreeSelection::default()}
                        label="Files"
                        options={multi_options()}
                        on_expand={|_: &[String], _| {}}
                        on_select={move |keys: Vec<String>, _| {
                            select_log.borrow_mut().push(keys)
                        }}
                    />
                }
            }
        })
        .expect("mount");

    let presenting = snapshot(&runtime);
    let root = presenting
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Tree))
        .expect("tree root");
    assert_eq!(
        root.semantics().state(SnapshotState::MultiSelectable),
        Some(true)
    );

    let alpha = label_id(&runtime, "Alpha");
    let bravo = label_id(&runtime, "Bravo");
    let charlie = label_id(&runtime, "Charlie");
    runtime.click_node(alpha).expect("select Alpha");
    click_with(&mut runtime, bravo, ctrl());
    assert_eq!(
        *select_log.borrow(),
        [
            vec![String::from("a")],
            vec![String::from("a"), String::from("b")]
        ]
    );
    assert_eq!(selected(&runtime, "Alpha"), Some(true));
    assert_eq!(selected(&runtime, "Bravo"), Some(true));
    assert_eq!(selected(&runtime, "Charlie"), Some(false));

    // Shift 用现有 anchor：从 Bravo 扩展到 Charlie。
    click_with(&mut runtime, charlie, shift());
    assert_eq!(
        select_log.borrow().last().cloned(),
        Some(vec![String::from("b"), String::from("c")])
    );

    runtime
        .dispatch_intent(Intent::keydown_with(
            charlie,
            Key::Character('a'),
            Code::Key('a'),
            ctrl(),
            false,
        ))
        .expect("ctrl+a");
    assert_eq!(
        select_log.borrow().last().cloned(),
        Some(vec![
            String::from("b"),
            String::from("c"),
            String::from("a"),
        ]),
        "Ctrl+A unions every visible enabled row into the existing selection order"
    );
}

#[test]
fn checkable_rows_expose_tri_state_and_toggle_the_subtree() {
    let check_log = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let nodes = vec![TreeNode::new("root", "Root").checkable(true).children([
        TreeNode::new("a", "Alpha").checkable(true),
        TreeNode::new("group", "Group").checkable(true).children([
            TreeNode::new("b", "Bravo").checkable(true),
            TreeNode::new("c", "Charlie").checkable(true),
        ]),
    ])];
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let check_log = Rc::clone(&check_log);
            move || {
                view! {
                    <Tree
                        nodes={nodes.clone()}
                        expanded={vec![String::from("root"), String::from("group")]}
                        selected={TreeSelection::default()}
                        label="Checks"
                        options={options()
                            .checked(vec!["b"])
                            .on_check(move |keys: Vec<String>, _| {
                                check_log.borrow_mut().push(keys)
                            })}
                        on_expand={|_: &[String], _| {}}
                        on_select={|_: Vec<String>, _| {}}
                    />
                }
            }
        })
        .expect("mount");

    let root_check = role_id(&runtime, "Root", Role::Checkbox);
    let presenting = snapshot(&runtime);
    let root = presenting.node(root_check).expect("root checkbox");
    assert_eq!(root.semantics().state(SnapshotState::Checked), Some(false));
    assert_eq!(
        root.semantics().state(SnapshotState::Indeterminate),
        Some(true),
        "one checked leaf makes the ancestors partial"
    );
    let bravo = role_id(&runtime, "Bravo", Role::Checkbox);
    assert_eq!(
        snapshot(&runtime)
            .node(bravo)
            .expect("Bravo")
            .semantics()
            .state(SnapshotState::Checked),
        Some(true)
    );

    // 指针点击复选框只切换勾选，不产生选择。
    runtime.click_node(root_check).expect("check root");
    assert_eq!(
        check_log.borrow().last().cloned(),
        Some(vec![
            String::from("root"),
            String::from("a"),
            String::from("group"),
            String::from("b"),
            String::from("c"),
        ]),
        "checking a partial parent checks the whole subtree in pre-order"
    );
    assert!(
        snapshot(&runtime)
            .elements()
            .all(|element| element.semantics().state(SnapshotState::Selected) != Some(true)),
        "checkbox clicks never change tree selection"
    );

    // 取消一个叶子：祖先回到部分选中，已勾选值只剩其它叶子。
    runtime.click_node(bravo).expect("uncheck Bravo");
    assert_eq!(
        check_log.borrow().last().cloned(),
        Some(vec![String::from("a"), String::from("c")])
    );
    let group_check = role_id(&runtime, "Group", Role::Checkbox);
    assert_eq!(
        snapshot(&runtime)
            .node(group_check)
            .expect("Group")
            .semantics()
            .state(SnapshotState::Indeterminate),
        Some(true)
    );

    // 辅助技术 Toggle 写入走同一路径。
    let charlie = role_id(&runtime, "Charlie", Role::Checkbox);
    runtime
        .change_node_with_subject(charlie, false, ChangeSubject::Toggle)
        .expect("toggle Charlie");
    assert_eq!(
        check_log.borrow().last().cloned(),
        Some(vec![String::from("a")])
    );
}

#[test]
fn space_toggles_checks_and_enter_selects_checkable_rows() {
    let check_log = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let select_log = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let nodes = vec![TreeNode::new("only", "Only").checkable(true)];
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let check_log = Rc::clone(&check_log);
            let select_log = Rc::clone(&select_log);
            move || {
                view! {
                    <Tree
                        nodes={nodes.clone()}
                        expanded={TreeExpansion::default()}
                        selected={TreeSelection::default()}
                        label="Checks"
                        options={options().on_check(move |keys: Vec<String>, _| {
                            check_log.borrow_mut().push(keys)
                        })}
                        on_expand={|_: &[String], _| {}}
                        on_select={move |keys: Vec<String>, _| {
                            select_log.borrow_mut().push(keys)
                        }}
                    />
                }
            }
        })
        .expect("mount");
    let only = label_id(&runtime, "Only");
    runtime.focus_node(only).expect("focus");
    key(&mut runtime, only, Key::Space);
    assert_eq!(
        check_log.borrow().last().cloned(),
        Some(vec![String::from("only")])
    );
    assert!(select_log.borrow().is_empty(), "Space checks, not selects");
    key(&mut runtime, only, Key::Enter);
    assert_eq!(
        select_log.borrow().last().cloned(),
        Some(vec![String::from("only")])
    );
}

#[test]
fn lazy_children_render_loading_error_and_ready_rows() {
    let nodes = vec![
        TreeNode::new("loading", "Loading node").lazy(TreeChildren::Loading),
        TreeNode::new("failed", "Failed node")
            .lazy(TreeChildren::Failed(String::from("Network error"))),
        TreeNode::new("ready", "Ready node").lazy(vec![TreeNode::new("child", "Loaded child")]),
    ];
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Tree
                    nodes={nodes}
                    expanded={TreeExpansion::default()}
                    selected={TreeSelection::default()}
                    label="Lazy"
                    options={TreeOptions::default()
                        .loading_text("Fetching…")
                        .row_height(px(24.0))
                        .max_height(px(240.0))}
                    on_expand={|_: &[String], _| {}}
                    on_select={|_: Vec<String>, _| {}}
                />
            }
        })
        .expect("mount");

    let loading = label_id(&runtime, "Loading node");
    runtime
        .change_node_with_subject(loading, true, ChangeSubject::Expanded)
        .expect("expand loading node");
    let presenting = snapshot(&runtime);
    let status = presenting.find_label("Fetching…").expect("loading status");
    assert_eq!(status.semantics().role(), Some(Role::TreeItem));
    assert!(status.disabled());
    assert_eq!(status.semantics().level(), Some(2));

    let failed = label_id(&runtime, "Failed node");
    runtime
        .change_node_with_subject(failed, true, ChangeSubject::Expanded)
        .expect("expand failed node");
    let presenting = snapshot(&runtime);
    let error = presenting.find_label("Network error").expect("error row");
    assert!(error.disabled());

    let ready = label_id(&runtime, "Ready node");
    runtime
        .change_node_with_subject(ready, true, ChangeSubject::Expanded)
        .expect("expand ready node");
    assert!(snapshot(&runtime).find_label("Loaded child").is_some());
}

#[test]
fn collapsing_a_multi_selection_prunes_hidden_keys() {
    let select_log = Rc::new(RefCell::new(Vec::<Vec<String>>::new()));
    let nodes = vec![
        TreeNode::new("root", "Root")
            .children([TreeNode::new("a", "Alpha"), TreeNode::new("b", "Bravo")]),
    ];
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let select_log = Rc::clone(&select_log);
            move || {
                view! {
                    <Tree
                        nodes={nodes.clone()}
                        expanded={TreeExpansion::from(vec![String::from("root")])}
                        selected={TreeSelection::default()}
                        label="Files"
                        options={multi_options()}
                        on_expand={|_: &[String], _| {}}
                        on_select={move |keys: Vec<String>, _| {
                            select_log.borrow_mut().push(keys)
                        }}
                    />
                }
            }
        })
        .expect("mount");
    let alpha = label_id(&runtime, "Alpha");
    let bravo = label_id(&runtime, "Bravo");
    runtime.click_node(alpha).expect("select Alpha");
    click_with(&mut runtime, bravo, ctrl());
    assert_eq!(
        select_log.borrow().last().cloned(),
        Some(vec![String::from("a"), String::from("b")])
    );

    let root = label_id(&runtime, "Root");
    runtime
        .change_node_with_subject(root, false, ChangeSubject::Expanded)
        .expect("collapse root");
    assert_eq!(
        select_log.borrow().last().cloned(),
        Some(vec![String::from("root")]),
        "hidden selected keys are pruned and the anchor takes the empty selection"
    );
}
