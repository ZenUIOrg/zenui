//! `Tree` 的公共入口矩阵：结构、键盘、选择、禁用、typeahead、受控与 UIA。
//!
//! 用例只经 `zenui::ui` 挂载组件，用 runtime 的公开输入入口驱动指针、键盘
//! 与辅助技术写入；断言读取已提交快照的角色、名称、状态、层级与动作。
//! 原生 UIA provider 的 pattern 与事件由既有的宿主矩阵覆盖。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotState;
use zenui::style::vocabulary::Role;
use zenui::ui::{Tree, TreeExpansion, TreeNode, TreeOptions, TreeSelection};

fn nodes() -> Vec<TreeNode> {
    vec![
        TreeNode::new("a", "Alpha").children([
            TreeNode::new("a1", "Alpha One").child(TreeNode::new("a1x", "Deep")),
            TreeNode::new("a2", "Alpha Two").disabled(true),
        ]),
        TreeNode::new("b", "Beta"),
    ]
}

fn options() -> TreeOptions {
    TreeOptions::default()
        .row_height(px(24.0))
        .max_height(px(240.0))
}

fn mods() -> Modifiers {
    Modifiers::new(false, false, false, false)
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

fn labels(runtime: &Runtime) -> Vec<String> {
    snapshot(runtime)
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::TreeItem))
        .filter_map(|element| element.label().map(str::to_owned))
        .collect()
}

fn focused_label(runtime: &Runtime) -> Option<String> {
    let presenting = snapshot(runtime);
    let id = presenting.focus()?;
    presenting.node(id)?.label().map(str::to_owned)
}

fn key(runtime: &mut Runtime, node: NodeId, key: Key) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            key,
            Code::Other(0),
            mods(),
            false,
        ))
        .expect("keydown turn");
}

fn type_char(runtime: &mut Runtime, node: NodeId, character: char) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            Key::Character(character),
            Code::Key(character),
            mods(),
            false,
        ))
        .expect("typeahead turn");
}

type ExpandLog = Rc<RefCell<Vec<Vec<String>>>>;
type SelectLog = Rc<RefCell<Vec<Vec<String>>>>;

fn logs() -> (ExpandLog, SelectLog) {
    (
        Rc::new(RefCell::new(Vec::new())),
        Rc::new(RefCell::new(Vec::new())),
    )
}

fn mount(expansion: TreeExpansion, selection: TreeSelection) -> (Runtime, ExpandLog, SelectLog) {
    mount_with(expansion, selection, options())
}

fn mount_with(
    expansion: TreeExpansion,
    selection: TreeSelection,
    tree_options: TreeOptions,
) -> (Runtime, ExpandLog, SelectLog) {
    let (expand_log, select_log) = logs();
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let expand_log = Rc::clone(&expand_log);
            let select_log = Rc::clone(&select_log);
            move || {
                let on_expand = {
                    let log = Rc::clone(&expand_log);
                    move |keys: &[String], _| log.borrow_mut().push(keys.to_vec())
                };
                let on_select = {
                    let log = Rc::clone(&select_log);
                    move |keys: Vec<String>, _| log.borrow_mut().push(keys)
                };
                view! {
                    <Tree
                        nodes={nodes()}
                        expanded={expansion.clone()}
                        selected={selection.clone()}
                        label="Files"
                        options={tree_options}
                        on_expand={on_expand}
                        on_select={on_select}
                    />
                }
            }
        })
        .expect("mount");
    (runtime, expand_log, select_log)
}

fn expanded(values: &[&str]) -> TreeExpansion {
    TreeExpansion::Uncontrolled(values.iter().map(|value| (*value).to_owned()).collect())
}

#[test]
fn structure_publishes_tree_treeitems_and_only_visible_rows() {
    let (runtime, _, _) = mount(TreeExpansion::default(), TreeSelection::default());
    let presenting = snapshot(&runtime);

    let tree: Vec<&SnapshotElement> = presenting
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Tree))
        .collect();
    assert_eq!(tree.len(), 1, "exactly one Tree container");
    assert_eq!(tree[0].label(), Some("Files"));

    assert_eq!(labels(&runtime), ["Alpha", "Beta"]);
    assert!(
        presenting.find_label("Deep").is_none(),
        "collapsed descendants never enter the committed tree"
    );

    let alpha = presenting.find_label("Alpha").expect("Alpha");
    assert_eq!(alpha.semantics().role(), Some(Role::TreeItem));
    assert_eq!(
        alpha.semantics().state(SnapshotState::Expanded),
        Some(false)
    );
    assert_eq!(alpha.semantics().level(), Some(1));
    assert!(
        alpha.semantics().has_action(SnapshotAction::Change),
        "tree items accept assistive expand/select writes"
    );
    assert!(
        alpha.semantics().has_action(SnapshotAction::Click),
        "pointer clicks select the row"
    );
    assert!(alpha.semantics().focusable());

    let beta = presenting.find_label("Beta").expect("Beta");
    assert_eq!(beta.semantics().level(), Some(1));
    assert_eq!(
        beta.semantics().state(SnapshotState::Expanded),
        None,
        "leaves expose no ExpandCollapse state"
    );
    assert_eq!(beta.semantics().state(SnapshotState::Selected), Some(false));

    let tab_stops: Vec<&SnapshotElement> = presenting
        .elements()
        .filter(|element| element.attr("tab-index").and_then(SnapshotAttr::as_bool) == Some(true))
        .collect();
    assert_eq!(tab_stops.len(), 1, "the roving group owns one tab stop");
    assert_eq!(tab_stops[0].label(), Some("Alpha"));
}

#[test]
fn keyboard_moves_selection_expands_collapses_and_finds_ends() {
    let (mut runtime, expand_log, select_log) =
        mount(TreeExpansion::default(), TreeSelection::default());
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");

    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Alpha Two", "Beta"]
    );
    assert_eq!(*expand_log.borrow(), [vec![String::from("a")]]);

    // 已展开时 Right 进入第一个子节点；选择跟随焦点。
    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha One"));
    assert_eq!(
        snapshot(&runtime)
            .find_label("Alpha One")
            .expect("Alpha One")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );
    assert_eq!(
        *select_log.borrow(),
        [vec![String::from("a1")]],
        "navigation publishes one selection proposal"
    );

    // 禁用的兄弟节点被跳过：Down 从 Alpha One 直接到 Beta。
    let alpha_one = label_id(&runtime, "Alpha One");
    key(&mut runtime, alpha_one, Key::ArrowDown);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Beta"));
    let beta = label_id(&runtime, "Beta");
    key(&mut runtime, beta, Key::ArrowUp);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha One"));

    // Alpha One 还有未展开的子节点：Right 先展开，再 Right 进入 Deep。
    key(&mut runtime, alpha_one, Key::ArrowRight);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Deep", "Alpha Two", "Beta"]
    );
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha One"));
    key(&mut runtime, alpha_one, Key::ArrowRight);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Deep"));

    // 叶子 Left 移到父节点；展开父节点 Left 收起并保持焦点。
    let deep = label_id(&runtime, "Deep");
    key(&mut runtime, deep, Key::ArrowLeft);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha One"));
    key(&mut runtime, alpha_one, Key::ArrowLeft);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Alpha Two", "Beta"],
        "collapsing Alpha One hides its child"
    );
    key(&mut runtime, alpha_one, Key::ArrowLeft);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha"));
    key(&mut runtime, alpha, Key::ArrowLeft);
    assert_eq!(labels(&runtime), ["Alpha", "Beta"]);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha"));
    assert_eq!(
        *expand_log.borrow(),
        [
            vec![String::from("a")],
            vec![String::from("a"), String::from("a1")],
            vec![String::from("a")],
            Vec::new(),
        ],
        "every expansion edge publishes the logical key set once"
    );

    // End/Home 在可见行上到首尾；禁用节点被跳过。
    key(&mut runtime, alpha, Key::End);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Beta"));
    let beta = label_id(&runtime, "Beta");
    key(&mut runtime, beta, Key::Home);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha"));
}

#[test]
fn rtl_swaps_the_expand_and_collapse_arrows() {
    use zenui::ui::behavior::roving::RovingDirection;

    let (mut runtime, expand_log, _) = mount_with(
        TreeExpansion::default(),
        TreeSelection::default(),
        options().direction(RovingDirection::Rtl),
    );
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");

    // RTL 中行尾是左侧：Left 展开，Right 收起或移到父节点。
    key(&mut runtime, alpha, Key::ArrowLeft);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Alpha Two", "Beta"]
    );
    assert_eq!(*expand_log.borrow(), [vec![String::from("a")]]);

    key(&mut runtime, alpha, Key::ArrowLeft);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha One"));
    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(focused_label(&runtime).as_deref(), Some("Alpha"));
    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(labels(&runtime), ["Alpha", "Beta"]);
    assert_eq!(
        *expand_log.borrow(),
        [vec![String::from("a")], Vec::new()],
        "RTL 的收起仍发布一次逻辑键集合"
    );
}

#[test]
fn enter_selects_without_changing_expansion_and_pointer_selects() {
    let (mut runtime, expand_log, select_log) =
        mount(TreeExpansion::default(), TreeSelection::default());
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(beta).expect("focus Beta");
    key(&mut runtime, beta, Key::Enter);
    assert_eq!(*select_log.borrow(), [vec![String::from("b")]]);
    assert!(expand_log.borrow().is_empty(), "Enter does not expand");

    runtime
        .click_node(label_id(&runtime, "Alpha"))
        .expect("click");
    let presenting = snapshot(&runtime);
    assert_eq!(
        presenting
            .find_label("Alpha")
            .expect("Alpha")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );
    assert_eq!(
        presenting
            .find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(false),
        "single selection is exclusive"
    );
    assert_eq!(
        *select_log.borrow(),
        [vec![String::from("b")], vec![String::from("a")]]
    );
}

#[test]
fn assistive_writes_expand_select_and_clear_exclusively() {
    let (mut runtime, expand_log, select_log) =
        mount(TreeExpansion::default(), TreeSelection::default());
    let alpha = label_id(&runtime, "Alpha");
    let beta = label_id(&runtime, "Beta");

    runtime
        .change_node_with_subject(alpha, true, ChangeSubject::Expanded)
        .expect("expand through change");
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Alpha Two", "Beta"]
    );
    assert_eq!(*expand_log.borrow(), [vec![String::from("a")]]);

    runtime
        .change_node_with_subject(beta, true, ChangeSubject::Selected)
        .expect("select Beta");
    assert_eq!(*select_log.borrow(), [vec![String::from("b")]]);

    // provider 的单选排他清理会对已选兄弟发送 selected=false。
    runtime
        .change_node_with_subject(beta, false, ChangeSubject::Selected)
        .expect("clear Beta");
    assert_eq!(
        *select_log.borrow(),
        [vec![String::from("b")], Vec::new()],
        "a deselect write clears the single selection"
    );
    assert_eq!(
        snapshot(&runtime)
            .find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(false)
    );

    runtime
        .change_node_with_subject(alpha, false, ChangeSubject::Expanded)
        .expect("collapse through change");
    assert_eq!(labels(&runtime), ["Alpha", "Beta"]);
    assert_eq!(*expand_log.borrow(), [vec![String::from("a")], Vec::new()]);
}

#[test]
fn collapsing_a_subtree_with_focus_moves_focus_and_selection_to_the_anchor() {
    let (mut runtime, _, select_log) = mount(expanded(&["a", "a1"]), TreeSelection::default());
    let deep = label_id(&runtime, "Deep");
    runtime.focus_node(deep).expect("focus Deep");
    assert_eq!(focused_label(&runtime).as_deref(), Some("Deep"));

    let alpha = label_id(&runtime, "Alpha");
    runtime
        .change_node_with_subject(alpha, false, ChangeSubject::Expanded)
        .expect("collapse Alpha");
    assert_eq!(labels(&runtime), ["Alpha", "Beta"]);
    assert_eq!(
        focused_label(&runtime).as_deref(),
        Some("Alpha"),
        "focus lands on the collapsed node instead of disappearing"
    );
    assert_eq!(
        select_log.borrow().last().cloned().unwrap_or_default(),
        [String::from("a")],
        "the selection follows the focus out of the hidden subtree"
    );
}

#[test]
fn disabled_nodes_and_their_subtrees_are_not_reachable() {
    let tree = vec![
        TreeNode::new("d", "Disabled")
            .disabled(true)
            .child(TreeNode::new("d1", "Locked child")),
        TreeNode::new("e", "Enabled"),
    ];
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Tree
                    nodes={tree}
                    expanded={expanded(&["d"])}
                    selected={TreeSelection::default()}
                    label="Files"
                    options={options()}
                    on_expand={|_: &[String], _| {}}
                    on_select={|_: Vec<String>, _| {}}
                />
            }
        })
        .expect("mount");

    let presenting = snapshot(&runtime);
    let disabled = presenting.find_label("Disabled").expect("Disabled");
    assert!(disabled.disabled());
    let child = presenting.find_label("Locked child").expect("child");
    assert!(child.disabled(), "disabling a node disables its subtree");

    let enabled = label_id(&runtime, "Enabled");
    let disabled_node = label_id(&runtime, "Disabled");
    runtime.focus_node(enabled).expect("focus");
    key(&mut runtime, enabled, Key::ArrowUp);
    assert_eq!(
        focused_label(&runtime).as_deref(),
        Some("Enabled"),
        "navigation skips disabled rows"
    );
    runtime
        .click_node(disabled_node)
        .expect("click disabled row");
    runtime
        .change_node_with_subject(disabled_node, true, ChangeSubject::Expanded)
        .expect("expand disabled row");
    assert_eq!(
        snapshot(&runtime)
            .find_label("Disabled")
            .expect("Disabled")
            .semantics()
            .state(SnapshotState::Expanded),
        Some(true),
        "the controlled initial value stays; user writes are refused"
    );
}

#[test]
fn typeahead_matches_all_visible_rows_and_cjk_labels() {
    let (mut runtime, _, _) = mount(expanded(&["a", "a1"]), TreeSelection::default());
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    type_char(&mut runtime, alpha, 'd');
    assert_eq!(
        focused_label(&runtime).as_deref(),
        Some("Deep"),
        "typeahead searches beyond the current siblings"
    );

    let cjk = vec![TreeNode::new("xin", "新建"), TreeNode::new("kai", "开始")];
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Tree
                    nodes={cjk}
                    expanded={TreeExpansion::default()}
                    selected={TreeSelection::default()}
                    label="菜单"
                    options={options()}
                    on_expand={|_: &[String], _| {}}
                    on_select={|_: Vec<String>, _| {}}
                />
            }
        })
        .expect("mount");
    let first = label_id(&runtime, "新建");
    runtime.focus_node(first).expect("focus first");
    type_char(&mut runtime, first, '开');
    assert_eq!(focused_label(&runtime).as_deref(), Some("开始"));
}

#[test]
fn externally_collapsed_focus_falls_back_to_the_first_visible_tab_stop() {
    let mut runtime = mount_controlled(false);
    runtime
        .click_label("Expand deep")
        .expect("expand a and a1 externally");
    let deep = label_id(&runtime, "Deep");
    runtime.focus_node(deep).expect("focus Deep");
    // 焦点先离开树：外部收起不会触发运行时的焦点迁移，tab stop 只能靠
    // 可见性回退。
    runtime.blur_node(deep).expect("blur Deep");
    runtime
        .click_label("Collapse programmatically")
        .expect("collapse externally");

    let presenting = snapshot(&runtime);
    let tab_stops: Vec<&SnapshotElement> = presenting
        .elements()
        .filter(|element| element.attr("tab-index").and_then(SnapshotAttr::as_bool) == Some(true))
        .collect();
    assert_eq!(tab_stops.len(), 1, "the tree keeps exactly one tab stop");
    assert_eq!(
        tab_stops[0].label(),
        Some("Alpha"),
        "a hidden remembered stop falls back to the first visible enabled row"
    );
}

#[component]
fn ControlledTree(apply: bool) -> MountResult<MountPlan> {
    let expanded = signal(Vec::<String>::new());
    let selected = signal(Vec::<String>::new());
    view! {
        <view>
            <button
                aria:label="Expand programmatically"
                on:click={move || expanded.set(vec![String::from("a")])}
            >
                "expand"
            </button>
            <button
                aria:label="Expand deep"
                on:click={move || {
                    expanded.set(vec![String::from("a"), String::from("a1")])
                }}
            >
                "expand deep"
            </button>
            <button
                aria:label="Collapse programmatically"
                on:click={move || expanded.set(Vec::new())}
            >
                "collapse"
            </button>
            <button
                aria:label="Select programmatically"
                on:click={move || selected.set(vec![String::from("b")])}
            >
                "select"
            </button>
            <Tree
                nodes={nodes()}
                expanded={expanded}
                selected={selected}
                label="Files"
                options={options()}
                on_expand={move |keys: &[String], _| {
                    if apply {
                        expanded.set(keys.to_vec());
                    }
                }}
                on_select={move |keys: Vec<String>, _| {
                    if apply {
                        selected.set(keys);
                    }
                }}
            />
        </view>
    }
}

fn mount_controlled(apply: bool) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || view! { <ControlledTree apply={apply} /> })
        .expect("mount");
    runtime
}

#[test]
fn controlled_values_are_authoritative_and_accept_or_reject_proposals() {
    // 父级拒绝提案：手势不改变可见行，外部写入仍然收敛。
    let mut runtime = mount_controlled(false);
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Beta"],
        "an ignored proposal leaves the parent value in force"
    );

    runtime
        .click_label("Expand programmatically")
        .expect("external expand");
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Alpha Two", "Beta"]
    );
    runtime
        .click_label("Select programmatically")
        .expect("external select");
    assert_eq!(
        snapshot(&runtime)
            .find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );

    // 父级接受提案：同一手势内收敛。
    let mut runtime = mount_controlled(true);
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Alpha One", "Alpha Two", "Beta"]
    );
    let beta = label_id(&runtime, "Beta");
    runtime.focus_node(beta).expect("focus Beta");
    key(&mut runtime, beta, Key::Enter);
    assert_eq!(
        snapshot(&runtime)
            .find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );
}

#[test]
fn tree_change_details_report_reason_source_and_honour_cancel() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type Seen = Rc<RefCell<Vec<(Vec<String>, ChangeReason, ChangeSource)>>>;
    let expand_seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let select_seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let check_seen: Seen = Rc::new(RefCell::new(Vec::new()));
    let cancel = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let expand_seen = Rc::clone(&expand_seen);
            let select_seen = Rc::clone(&select_seen);
            let check_seen = Rc::clone(&check_seen);
            let cancel = Rc::clone(&cancel);
            move || {
                let on_expand = {
                    let expand_seen = Rc::clone(&expand_seen);
                    let cancel = Rc::clone(&cancel);
                    move |keys: &[String], details: ChangeDetails| {
                        expand_seen.borrow_mut().push((
                            keys.to_vec(),
                            details.reason(),
                            details.source(),
                        ));
                        if cancel.get() {
                            details.cancel();
                        }
                    }
                };
                let on_select = {
                    let select_seen = Rc::clone(&select_seen);
                    let cancel = Rc::clone(&cancel);
                    move |keys: Vec<String>, details: ChangeDetails| {
                        select_seen
                            .borrow_mut()
                            .push((keys, details.reason(), details.source()));
                        if cancel.get() {
                            details.cancel();
                        }
                    }
                };
                let on_check = {
                    let check_seen = Rc::clone(&check_seen);
                    let cancel = Rc::clone(&cancel);
                    move |keys: Vec<String>, details: ChangeDetails| {
                        check_seen
                            .borrow_mut()
                            .push((keys, details.reason(), details.source()));
                        if cancel.get() {
                            details.cancel();
                        }
                    }
                };
                let tree_nodes = vec![
                    TreeNode::new("a", "Alpha")
                        .checkable(true)
                        .child(TreeNode::new("a1", "Alpha One").checkable(true)),
                    TreeNode::new("b", "Beta").checkable(true),
                ];
                view! {
                    <Tree
                        nodes={tree_nodes}
                        expanded={TreeExpansion::default()}
                        selected={TreeSelection::none()}
                        label="Files"
                        options={options().on_check(on_check)}
                        on_expand={on_expand}
                        on_select={on_select}
                    />
                }
            }
        })
        .expect("mount tree");

    // 1. 键盘 ArrowRight 展开 -> ListNavigation + Keyboard。
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    key(&mut runtime, alpha, Key::ArrowRight);
    assert_eq!(labels(&runtime), ["Alpha", "Alpha One", "Beta"]);
    // 2. 键盘 Space 勾选 -> ItemPress + Keyboard。
    key(&mut runtime, alpha, Key::Space);
    // 3. 触控点击选中 Beta -> ItemPress + Touch。
    let beta = label_id(&runtime, "Beta");
    let rect = Rect::new(0.0, 0.0, 120.0, 24.0);
    let path = HitPath::new(vec![HitLevel::new(beta, rect)]);
    for kind in [PointerEventKind::Down, PointerEventKind::Up] {
        runtime
            .dispatch_pointer(
                PointerInput::new(kind, 1, PointerType::Touch, Point::new(10.0, 10.0))
                    .with_button(Some(MouseButton::Primary))
                    .with_buttons(if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    })
                    .with_hit_path(Some(path.clone())),
            )
            .expect("touch click");
    }
    // 4. UIA 折叠 Alpha -> ItemPress + Virtual。
    let alpha = label_id(&runtime, "Alpha");
    runtime
        .change_node_with_subject(alpha, false, zenui::view::ChangeSubject::Expanded)
        .expect("uia collapse");
    assert_eq!(labels(&runtime), ["Alpha", "Beta"]);

    // 5. cancel() 阻止展开、选中与勾选提交。
    cancel.set(true);
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus Alpha");
    key(&mut runtime, alpha, Key::ArrowRight);
    key(&mut runtime, alpha, Key::Enter);
    key(&mut runtime, alpha, Key::Space);
    assert_eq!(
        labels(&runtime),
        ["Alpha", "Beta"],
        "canceled expand keeps Alpha collapsed"
    );
    assert_eq!(
        snapshot(&runtime)
            .find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true),
        "canceled select keeps Beta selected"
    );

    assert_eq!(
        *expand_seen.borrow(),
        vec![
            (
                vec!["a".into()],
                ChangeReason::ListNavigation,
                ChangeSource::Keyboard
            ),
            (vec![], ChangeReason::ItemPress, ChangeSource::Virtual),
            (
                vec!["a".into()],
                ChangeReason::ListNavigation,
                ChangeSource::Keyboard
            ),
        ]
    );
    assert_eq!(
        *select_seen.borrow(),
        vec![
            (
                vec!["b".into()],
                ChangeReason::ItemPress,
                ChangeSource::Touch
            ),
            (
                vec!["a".into()],
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
        ]
    );
    assert_eq!(
        *check_seen.borrow(),
        vec![
            (
                vec!["a".into(), "a1".into()],
                ChangeReason::ItemPress,
                ChangeSource::Keyboard
            ),
            (vec![], ChangeReason::ItemPress, ChangeSource::Keyboard),
        ]
    );
}

#[test]
fn collapsing_tree_prunes_hidden_selection_even_when_on_select_cancels_and_emits_once() {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use zenui::ui::behavior::kernel::ChangeDetails;

    // 1. 多选非受控树：折叠包含已选后代的节点，即使 `on_select` 调用 `details.cancel()`，
    //    被隐藏的选中键也必须从已提交选择中剪除（重新展开时不再处于选中态），且只触发一次回调。
    let multi_cancel = Rc::new(Cell::new(false));
    let multi_seen: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt_multi = Runtime::with_clock(FakeClock::new());
    rt_multi
        .mount({
            let cancel = Rc::clone(&multi_cancel);
            let seen = Rc::clone(&multi_seen);
            move || {
                let nodes = vec![
                    TreeNode::new("a", "Alpha").child(TreeNode::new("a1", "Alpha One")),
                    TreeNode::new("b", "Beta"),
                ];
                let on_select = move |keys: Vec<String>, details: ChangeDetails| {
                    seen.borrow_mut().push(keys);
                    if cancel.get() {
                        details.cancel();
                    }
                };
                view! {
                    <Tree
                        label="MultiPrune"
                        nodes={nodes}
                        expanded={expanded(&["a"])}
                        selected={TreeSelection::from(vec!["a1", "b"])}
                        options={options().multiple(true)}
                        on_expand={|_keys: &[String], _| {}}
                        on_select={on_select}
                    />
                }
            }
        })
        .expect("mount multi tree");

    multi_cancel.set(true);
    let alpha = label_id(&rt_multi, "Alpha");
    rt_multi.focus_node(alpha).expect("focus Alpha");
    key(&mut rt_multi, alpha, Key::ArrowLeft);
    assert_eq!(labels(&rt_multi), ["Alpha", "Beta"]);
    assert_eq!(
        *multi_seen.borrow(),
        vec![vec!["b".to_owned()]],
        "multi-select collapse pruning must notify on_select once with pruned selection"
    );
    // 重新展开 Alpha：已隐藏并被剪除的 Alpha One 不得残留为选中状态，Beta 保持选中。
    let alpha = label_id(&rt_multi, "Alpha");
    key(&mut rt_multi, alpha, Key::ArrowRight);
    assert_eq!(labels(&rt_multi), ["Alpha", "Alpha One", "Beta"]);
    assert_eq!(
        snapshot(&rt_multi)
            .find_label("Alpha One")
            .expect("Alpha One")
            .semantics()
            .state(SnapshotState::Selected),
        Some(false),
        "canceling on_select during collapse must not leave hidden descendant selected"
    );
    assert_eq!(
        snapshot(&rt_multi)
            .find_label("Beta")
            .expect("Beta")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );

    // 2. 单选非受控树：选中子节点后折叠父节点，即使 `on_select` 调用 `details.cancel()`，
    //    也必须只触发一次 `on_select(["a"])` 并把已提交选择落到折叠祖先。
    let single_cancel = Rc::new(Cell::new(false));
    let single_seen: Rc<RefCell<Vec<Vec<String>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt_single = Runtime::with_clock(FakeClock::new());
    rt_single
        .mount({
            let cancel = Rc::clone(&single_cancel);
            let seen = Rc::clone(&single_seen);
            move || {
                let nodes = vec![
                    TreeNode::new("a", "Alpha").child(TreeNode::new("a1", "Alpha One")),
                    TreeNode::new("b", "Beta"),
                ];
                let on_select = move |keys: Vec<String>, details: ChangeDetails| {
                    seen.borrow_mut().push(keys);
                    if cancel.get() {
                        details.cancel();
                    }
                };
                view! {
                    <Tree
                        label="SinglePrune"
                        nodes={nodes}
                        expanded={expanded(&["a"])}
                        selected={TreeSelection::single("a1")}
                        options={options()}
                        on_expand={|_keys: &[String], _| {}}
                        on_select={on_select}
                    />
                }
            }
        })
        .expect("mount single tree");

    single_cancel.set(true);
    let alpha = label_id(&rt_single, "Alpha");
    rt_single.focus_node(alpha).expect("focus Alpha");
    key(&mut rt_single, alpha, Key::ArrowLeft);
    assert_eq!(labels(&rt_single), ["Alpha", "Beta"]);
    assert_eq!(
        *single_seen.borrow(),
        vec![vec!["a".to_owned()]],
        "single-select collapse must emit on_select exactly once with collapsed ancestor"
    );
    assert_eq!(
        snapshot(&rt_single)
            .find_label("Alpha")
            .expect("Alpha")
            .semantics()
            .state(SnapshotState::Selected),
        Some(true)
    );
    let alpha = label_id(&rt_single, "Alpha");
    key(&mut rt_single, alpha, Key::ArrowRight);
    assert_eq!(
        snapshot(&rt_single)
            .find_label("Alpha One")
            .expect("Alpha One")
            .semantics()
            .state(SnapshotState::Selected),
        Some(false),
        "single-select collapse must not leave hidden descendant selected"
    );
}
