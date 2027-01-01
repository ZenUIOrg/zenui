//! `Tree` 高级矩阵在公共测试宿主上的辅助功能证据：多选容器、三态复选框
//! 与延迟状态行。用例只经 facade 挂载组件；断言来自已提交快照与场景派生
//! 的中立辅助功能树。可勾选行的行与复选框共享名称，指针路径按结构与
//! 场景矩形定位，避免按名称解析的歧义。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::ui::{Tree, TreeChildren, TreeExpansion, TreeNode, TreeOptions, TreeSelection};
use zenui_test::{AccessibleNode, ControlType, TestApp, TestWindow};

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

#[component]
fn CheckTreeProbe(
    nodes: Vec<TreeNode>,
    expanded: TreeExpansion,
    options: TreeOptions,
) -> MountResult<MountPlan> {
    view! {
        <view class="w-full">
            <Tree
                nodes={nodes}
                expanded={expanded}
                selected={TreeSelection::default()}
                label="Checks"
                options={options}
                on_expand={|_: &[String], _| {}}
                on_select={|_: Vec<String>, _| {}}
            />
        </view>
    }
}

fn shown(
    nodes: Vec<TreeNode>,
    expanded: Vec<&str>,
    checked: Vec<&str>,
    options: TreeOptions,
) -> (TestApp, WindowCtx) {
    let expansion =
        TreeExpansion::Uncontrolled(expanded.iter().map(|key| (*key).to_owned()).collect());
    let nodes = std::rc::Rc::new(nodes);
    let expansion = std::rc::Rc::new(expansion);
    let options = std::rc::Rc::new(options.checked(checked));
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(480, 360),
            move |_| {
                let nodes = (*nodes).clone();
                let expansion = (*expansion).clone();
                let options = (*options).clone();
                view! {
                    <CheckTreeProbe nodes={nodes} expanded={expansion} options={options} />
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn a11y_checkbox<'a>(win: &'a mut TestWindow, name: &str) -> &'a AccessibleNode {
    win.a11y()
        .expect("accessibility")
        .iter()
        .find(|node| node.name() == name && node.control_type() == ControlType::CheckBox)
        .unwrap_or_else(|| panic!("checkbox `{name}`"))
}

/// 按名称与控件类型解析已提交节点；行与复选框共享名称。
fn a11y_id(win: &mut TestWindow, name: &str, control: ControlType) -> NodeId {
    win.a11y()
        .expect("accessibility")
        .iter()
        .find(|node| node.name() == name && node.control_type() == control)
        .and_then(AccessibleNode::node_id)
        .unwrap_or_else(|| panic!("`{name}` with {control:?}"))
}

/// 按场景矩形点击一个已提交节点。
fn click_node(win: &mut TestWindow, node: NodeId) {
    let rect = win
        .scene()
        .expect("scene")
        .node(node)
        .expect("scene node")
        .rect();
    win.click_at(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
        .expect("click");
}

fn options() -> TreeOptions {
    TreeOptions::default()
        .row_height(px(24.0))
        .max_height(px(240.0))
}

#[test]
fn a_multi_select_tree_publishes_the_container_capability_and_selection() {
    let nodes = vec![TreeNode::new("a", "Alpha"), TreeNode::new("b", "Bravo")];
    let (mut app, window) = shown(nodes, Vec::new(), Vec::new(), options().multiple(true));
    let mut win = app.window(window).expect("window");
    {
        let tree = win.a11y().expect("accessibility");
        let root = tree
            .iter()
            .find(|node| node.control_type() == ControlType::Tree)
            .expect("tree root");
        assert_eq!(root.multi_selectable(), Some(true));
    }

    win.focus("Alpha").expect("focus Alpha");
    win.key(Key::Space, mods()).expect("select Alpha");
    win.key(Key::ArrowDown, mods()).expect("move to Bravo");
    win.key(Key::Space, mods()).expect("toggle Bravo");
    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        tree.iter()
            .find(|node| node.name() == "Alpha")
            .expect("Alpha")
            .selected(),
        Some(true)
    );
    assert_eq!(
        tree.iter()
            .find(|node| node.name() == "Bravo")
            .expect("Bravo")
            .selected(),
        Some(true)
    );
}

#[test]
fn checkable_rows_publish_treeitem_and_nested_checkbox_state() {
    let nodes = vec![TreeNode::new("root", "Root").checkable(true).children([
        TreeNode::new("a", "Alpha").checkable(true),
        TreeNode::new("group", "Group").checkable(true).children([
            TreeNode::new("b", "Bravo").checkable(true),
            TreeNode::new("c", "Charlie").checkable(true),
        ]),
    ])];
    let (mut app, window) = shown(nodes, vec!["root", "group"], vec!["b"], options());
    let mut win = app.window(window).expect("window");
    {
        let root_check = a11y_checkbox(&mut win, "Root");
        assert_eq!(root_check.toggle_state(), Some(false));
        assert_eq!(root_check.indeterminate(), Some(true));
        assert!(!root_check.focusable(), "the checkbox is not a tab stop");
    }
    {
        let bravo = a11y_checkbox(&mut win, "Bravo");
        assert_eq!(bravo.toggle_state(), Some(true));
    }

    // 行获得焦点后 Space 切换整棵可勾选子树。
    let root_row = a11y_id(&mut win, "Root", ControlType::TreeItem);
    click_node(&mut win, root_row);
    win.key(Key::Space, mods()).expect("check the root subtree");
    {
        let bravo = a11y_checkbox(&mut win, "Bravo");
        assert_eq!(bravo.toggle_state(), Some(true));
        let root = a11y_checkbox(&mut win, "Root");
        assert_eq!(root.toggle_state(), Some(true));
        assert_eq!(root.indeterminate(), Some(false));
    }

    // 指针点击复选框取消一个叶子，祖先回到部分选中。
    let bravo_check = a11y_id(&mut win, "Bravo", ControlType::CheckBox);
    click_node(&mut win, bravo_check);
    {
        let root = a11y_checkbox(&mut win, "Root");
        assert_eq!(root.indeterminate(), Some(true));
        let bravo = a11y_checkbox(&mut win, "Bravo");
        assert_eq!(bravo.toggle_state(), Some(false));
    }
}

#[test]
fn lazy_loading_and_error_rows_are_disabled_treeitems() {
    let nodes = vec![
        TreeNode::new("loading", "Loading node").lazy(TreeChildren::Loading),
        TreeNode::new("failed", "Failed node")
            .lazy(TreeChildren::Failed(String::from("Network error"))),
    ];
    let (mut app, window) = shown(
        nodes,
        Vec::new(),
        Vec::new(),
        options().loading_text("Fetching…"),
    );
    let mut win = app.window(window).expect("window");

    win.focus("Loading node").expect("focus");
    win.key(Key::ArrowRight, mods()).expect("expand loading");
    win.focus("Failed node").expect("focus failed");
    win.key(Key::ArrowRight, mods()).expect("expand failed");

    let tree = win.a11y().expect("accessibility");
    for name in ["Fetching…", "Network error"] {
        let node = tree
            .iter()
            .find(|node| node.name() == name)
            .unwrap_or_else(|| panic!("status row `{name}`"));
        assert_eq!(node.control_type(), ControlType::TreeItem);
        assert!(!node.enabled());
        assert!(!node.focusable());
        assert_eq!(node.level(), Some(2));
        assert_eq!(node.selected(), None, "status rows are not SelectionItems");
    }
}
