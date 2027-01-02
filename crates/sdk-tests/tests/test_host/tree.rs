//! `Tree` 在公共测试宿主上的结构、辅助功能、滚动显露、RTL 与规模矩阵。
//!
//! 用例只经 facade 挂载组件；输入走测试宿主的指针与键盘注入，语义断言
//! 读取从已提交快照与场景派生的中立辅助功能树，滚动断言读取确定性的场景
//! 几何投影。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::Direction;
use zenui::ui::{Tree, TreeExpansion, TreeNode, TreeOptions, TreeSelection};
use zenui_test::{
    AccessibilitySnapshot, AccessibleNode, ControlType, SceneSummary, TestApp, TestSceneNode,
    TestWindow,
};

fn files() -> Vec<TreeNode> {
    vec![
        TreeNode::new("src", "src")
            .icon(zenui::icons::SEARCH)
            .children([
                TreeNode::new("lib", "lib")
                    .icon(zenui::icons::SEARCH)
                    .child(TreeNode::new("main", "main.rs").icon(zenui::icons::CHECK)),
                TreeNode::new("assets", "assets")
                    .icon(zenui::icons::SEARCH)
                    .disabled(true),
            ]),
        TreeNode::new("readme", "README").icon(zenui::icons::CHECK),
    ]
}

fn rows() -> Vec<TreeNode> {
    (0..40)
        .map(|index| TreeNode::new(format!("row{index}"), format!("Row {index}")))
        .collect()
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
}

#[component]
fn TreeProbe(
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
                label="Files"
                options={options}
                on_expand={|_: &[String], _| {}}
                on_select={|_: Vec<String>, _| {}}
            />
        </view>
    }
}

fn shown(nodes: Vec<TreeNode>, expanded: Vec<&str>, options: TreeOptions) -> (TestApp, WindowCtx) {
    let expansion =
        TreeExpansion::Uncontrolled(expanded.iter().map(|key| (*key).to_owned()).collect());
    let nodes = std::rc::Rc::new(nodes);
    let expansion = std::rc::Rc::new(expansion);
    let options = std::rc::Rc::new(options);
    let mut app = TestApp::new();
    app.declare_windows(move |catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(480, 360),
            move |_| {
                let nodes = (*nodes).clone();
                let expansion = (*expansion).clone();
                let options = (*options).clone();
                view! {
                    <TreeProbe
                        nodes={nodes}
                        expanded={expansion}
                        options={options}
                    />
                }
            },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    (app, window)
}

fn a11y_node<'a>(tree: &'a AccessibilitySnapshot, name: &str) -> &'a AccessibleNode {
    tree.iter()
        .find(|node| node.name() == name)
        .unwrap_or_else(|| panic!("accessible node `{name}`"))
}

fn scene_node<'a>(summary: &'a SceneSummary, path: &str) -> &'a TestSceneNode {
    summary
        .nodes
        .iter()
        .find(|node| node.path.as_deref() == Some(path))
        .unwrap_or_else(|| panic!("scene node at `{path}`"))
}

fn row_path(win: &TestWindow, label: &str) -> String {
    win.node(label).expect("row").path
}

#[test]
fn the_accessible_tree_mirrors_visible_rows_levels_and_selection() {
    let (mut app, window) = shown(
        files(),
        vec!["src"],
        TreeOptions::default()
            .row_height(px(24.0))
            .max_height(px(240.0)),
    );
    let mut win = app.window(window).expect("window");
    let tree = win.a11y().expect("accessibility");

    let root = a11y_node(tree, "Files");
    assert_eq!(root.control_type(), ControlType::Tree);
    assert!(root.is_selection_container());
    assert_eq!(root.multi_selectable(), Some(false));

    let src = a11y_node(tree, "src");
    assert_eq!(src.control_type(), ControlType::TreeItem);
    assert_eq!(src.level(), Some(1));
    assert_eq!(src.position_in_set(), Some(1));
    assert_eq!(src.size_of_set(), Some(4));
    assert_eq!(src.expanded(), Some(true));
    assert_eq!(src.selected(), Some(false));
    assert!(src.focusable());

    let lib = a11y_node(tree, "lib");
    assert_eq!(lib.level(), Some(2));
    assert_eq!(lib.position_in_set(), Some(2));
    assert_eq!(lib.expanded(), Some(false));

    let assets = a11y_node(tree, "assets");
    assert!(!assets.enabled());
    assert!(!assets.focusable(), "disabled rows leave the focus order");
    assert_eq!(assets.level(), Some(2));

    assert!(
        tree.iter().all(|node| node.name() != "main.rs"),
        "collapsed descendants never enter the tree"
    );

    win.focus("src").expect("focus src");
    win.key(Key::ArrowRight, mods()).expect("move to lib");
    win.key(Key::ArrowRight, mods()).expect("expand lib");
    let tree = win.a11y().expect("accessibility");
    let main = a11y_node(tree, "main.rs");
    assert_eq!(main.control_type(), ControlType::TreeItem);
    assert_eq!(main.level(), Some(3));
    assert_eq!(main.position_in_set(), Some(3));
    assert_eq!(main.size_of_set(), Some(5));
    assert_eq!(a11y_node(tree, "lib").expanded(), Some(true));

    win.click("README").expect("click README");
    let tree = win.a11y().expect("accessibility");
    assert_eq!(a11y_node(tree, "README").selected(), Some(true));
    assert_eq!(a11y_node(tree, "src").selected(), Some(false));
}

#[test]
fn keyboard_reveal_scrolls_the_focused_row_into_the_viewport() {
    let (mut app, window) = shown(
        rows(),
        Vec::new(),
        TreeOptions::default()
            .row_height(px(16.0))
            .max_height(px(80.0)),
    );
    let mut win = app.window(window).expect("window");
    let panel_path = row_path(&win, "Files");
    let target_path = row_path(&win, "Row 39");

    let summary = win.scene_summary().expect("scene");
    let panel = scene_node(&summary, &panel_path).rect;
    assert!(
        !scene_node(&summary, &target_path).visible,
        "the last row starts outside the tree viewport"
    );

    win.focus("Row 0").expect("focus the first row");
    win.key(Key::End, mods()).expect("move to the last row");
    assert_eq!(
        win.tree().expect("tree").focus.as_deref(),
        Some(target_path.as_str())
    );

    let summary = win.scene_summary().expect("scene");
    let focused = summary
        .nodes
        .iter()
        .find(|node| node.focused)
        .expect("a focused scene element");
    assert!(focused.visible, "focus reveal brings the row into view");
    assert!(
        focused.rect.y >= panel.y && focused.rect.y + focused.rect.height <= panel.y + panel.height,
        "the revealed row sits inside the tree viewport: {focused:?} vs {panel:?}"
    );

    // 内容范围超过视口：场景把树根发布为垂直滚动容器。
    assert!(
        summary
            .nodes
            .iter()
            .any(|node| node.path.as_deref() == Some(panel_path.as_str())),
        "the tree panel stays a committed scroll viewport"
    );
}

fn indent_spacer(summary: &SceneSummary) -> TestSceneNode {
    summary
        .nodes
        .iter()
        .find(|node| node.tag == "view" && node.rect.width == 48)
        .expect("the level-2 indent spacer")
        .clone()
}

#[test]
fn rtl_indentation_moves_to_the_inline_start() {
    let (mut app, window) = shown(
        files(),
        vec!["src"],
        TreeOptions::default()
            .row_height(px(16.0))
            .max_height(px(240.0)),
    );
    let (panel, ltr) = {
        let mut win = app.window(window).expect("window");
        let panel_path = row_path(&win, "Files");
        let summary = win.scene_summary().expect("scene");
        (
            scene_node(&summary, &panel_path).rect,
            indent_spacer(&summary),
        )
    };
    assert!(
        ltr.rect.x < panel.x + panel.width / 2,
        "LTR indentation starts at the left edge"
    );

    app.host_mut().set_direction(Direction::Rtl);
    let mut win = app.window(window).expect("window");
    let summary = win.scene_summary().expect("scene");
    let rtl = indent_spacer(&summary);
    assert!(
        rtl.rect.x > panel.x + panel.width / 2,
        "RTL indentation moves to the right edge: {rtl:?} vs {panel:?}"
    );
    assert!(
        rtl.rect.x > ltr.rect.x,
        "the indent spacer flips to the inline start"
    );
}

#[test]
fn only_expanded_paths_are_mounted_for_large_trees() {
    let nodes: Vec<TreeNode> = (0..1_000)
        .map(|index| {
            TreeNode::new(format!("root{index}"), format!("Root {index}")).child(TreeNode::new(
                format!("child{index}"),
                format!("Child {index}"),
            ))
        })
        .collect();
    let (mut app, window) = shown(
        nodes,
        Vec::new(),
        TreeOptions::default()
            .row_height(px(16.0))
            .max_height(px(320.0)),
    );
    let mut win = app.window(window).expect("window");

    assert_eq!(
        tree_item_count(&mut win),
        1_000,
        "collapsed children are not mounted: 2,000 nodes, 1,000 visible rows"
    );
    assert!(win.node("Child 999").is_err());

    win.focus("Root 999").expect("focus the last root");
    win.key(Key::ArrowRight, mods())
        .expect("expand the last root");
    assert!(
        win.node("Child 999").is_ok(),
        "expanding mounts only that subtree's children"
    );
    assert_eq!(tree_item_count(&mut win), 1_001);
}

fn tree_item_count(win: &mut TestWindow) -> usize {
    win.a11y()
        .expect("accessibility")
        .iter()
        .filter(|node| node.control_type() == ControlType::TreeItem)
        .count()
}

#[component]
fn ShowTreeProbe() -> MountResult<MountPlan> {
    let open = signal(false);
    view! {
        <view>
            <button
                aria:label="Toggle tree"
                on:click={move || open.set(!open.get())}
            >
                "toggle"
            </button>
            <Show when={open}>
                <TreeProbe
                    nodes={files()}
                    expanded={TreeExpansion::Uncontrolled(vec![String::from("src")])}
                    options={TreeOptions::default()
                        .row_height(px(24.0))
                        .max_height(px(240.0))}
                />
            </Show>
        </view>
    }
}

#[test]
fn a_tree_mounts_and_unmounts_inside_a_show_branch() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(
            WindowSpec::new("main").primary().sized(480, 360),
            |_| view! { <ShowTreeProbe /> },
        )?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("window");
    assert!(win.node("src").is_err(), "the tree starts unmounted");

    win.click("Toggle tree").expect("open the branch");
    assert!(win.node("src").is_ok(), "the tree mounts inside the Show");
    assert_eq!(tree_item_count(&mut win), 4);

    win.click("Toggle tree").expect("close the branch");
    assert!(
        win.node("src").is_err(),
        "the tree unmounts with the branch"
    );
}
