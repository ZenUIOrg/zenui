use super::*;
use zenui_core::model::SchemaBuilder;

static OUTER: Sheet = Sheet::scope(&["outer"]);
static INNER: Sheet = Sheet::scope(&["inner"]);

fn tokens() -> &'static Sheet {
    Sheet::interned_class_tokens(&["flex"])
}

fn element(tag: &'static str) -> PlanNode {
    super::element(tag, Vec::new(), Vec::new())
}

fn scopes(node: &PlanNode) -> Vec<&'static [&'static str]> {
    let PlanNode::Element(element) = node else {
        panic!("expected an element");
    };
    element.compose.as_deref().map_or_else(Vec::new, |compose| {
        compose
            .scopes()
            .iter()
            .map(|sheet| sheet.sheet().hooks())
            .collect()
    })
}

fn callers(node: &PlanNode) -> Vec<&'static [&'static str]> {
    let PlanNode::Element(element) = node else {
        panic!("expected an element");
    };
    element.compose.as_deref().map_or_else(Vec::new, |compose| {
        compose
            .callers()
            .iter()
            .filter_map(|sheet| sheet.sheet().tokens())
            .collect()
    })
}

fn roots(plan: MountPlan) -> Vec<PlanNode> {
    plan.into_nodes()
}

#[test]
fn an_element_takes_the_scope_and_the_caller_sheet_into_its_compose_input() {
    let node = element("view").in_scope(&OUTER).with_caller_sheet(tokens());
    assert_eq!(scopes(&node), vec![&["outer"][..]]);
    assert_eq!(callers(&node), vec![&["flex"][..]]);
}

#[test]
fn a_component_root_belongs_to_the_parent_scope_and_its_interior_does_not() {
    let child = component("Child", move || {
        Ok(MountPlan::new(vec![
            super::element("view", Vec::new(), vec![element("text")]).in_scope(&INNER),
            component("Grand", move || Ok(MountPlan::new(vec![element("text")]))),
        ]))
    });
    let PlanNode::Component(child) = child.in_scope(&OUTER) else {
        panic!("expected a component");
    };
    let mut nodes = roots((child.mount)().expect("child mounts"));

    // 子组件的根上两张作用域表都在 components 原点：子组件自己的在前，父组件
    // 的在后。级联键的其余部分相同时后写者胜，所以父作用域胜过子组件自己的
    // 作用域——调用方覆盖被调用方的默认值，与 utilities 覆盖 components 同理。
    assert_eq!(scopes(&nodes[0]), vec![&["inner"][..], &["outer"][..]]);
    let PlanNode::Element(root) = &nodes[0] else {
        panic!("expected an element");
    };
    let PlanNode::Element(interior) = &root.children[0] else {
        panic!("expected an element");
    };
    assert!(
        interior
            .compose
            .as_deref()
            .is_none_or(|c| c.scopes().is_empty()),
        "子组件内部的元素不属于父作用域"
    );

    // 根本身是组件节点时，外层作用域沿根继续传给孙组件的根。
    let PlanNode::Component(grand) = nodes.remove(1) else {
        panic!("expected a component");
    };
    let grand = roots((grand.mount)().expect("grandchild mounts"));
    assert_eq!(scopes(&grand[0]), vec![&["outer"][..]]);
}

#[test]
fn a_structural_root_carries_the_outer_scope_into_its_branch() {
    let branch = || Ok(MountPlan::new(vec![element("view")]));
    let node = show(Read::Static(true), branch, None);
    let PlanNode::Show(plan) = node.in_scope(&OUTER) else {
        panic!("expected a Show");
    };
    let then = roots(plan.then.mount().expect("branch"));
    assert_eq!(scopes(&then[0]), vec![&["outer"][..]]);

    let fallback = ChildrenFactory::from(branch);
    let node = show(
        Read::Static(true),
        || Ok(MountPlan::new(Vec::new())),
        Some(fallback),
    );
    let PlanNode::Show(plan) = node.in_scope(&OUTER) else {
        panic!("expected a Show");
    };
    let fallback = roots(plan.fallback.expect("fallback").mount().expect("fallback"));
    assert_eq!(scopes(&fallback[0]), vec![&["outer"][..]]);

    let factory = PlanNode::Factory(ChildrenFactory::from(branch));
    let PlanNode::Factory(factory) = factory.in_scope(&OUTER) else {
        panic!("expected a factory");
    };
    let produced = roots(factory.mount().expect("factory"));
    assert_eq!(scopes(&produced[0]), vec![&["outer"][..]]);
}

#[derive(Clone)]
struct Item(u32);

impl Row for Item {
    type Key = u32;

    fn key(&self) -> Self::Key {
        self.0
    }
}

#[test]
fn a_for_row_root_takes_the_outer_scope() {
    let store = ModelStore::new(SchemaBuilder::new().build().expect("empty schema"));
    let (id, _changes) = store.insert(Item(1)).expect("insert");
    let source = ForSource::new(store.clone(), store.rowset([id]));
    let node = for_each(
        source,
        |row: &Item| row.key(),
        |_row| Ok(MountPlan::new(vec![element("view")])),
    );
    let PlanNode::For(plan) = node.in_scope(&OUTER) else {
        panic!("expected a For");
    };
    let row = plan
        .driver
        .mount_row(ErasedRowView {
            id,
            store: ErasedStore { store: store.id() },
            row: Rc::new(Item(1)),
        })
        .expect("row mounts");
    let nodes = roots(row);
    assert_eq!(scopes(&nodes[0]), vec![&["outer"][..]]);
    assert!(plan.driver.row_live(id));
}

#[test]
fn text_and_children_slots_are_left_to_the_view_that_created_them() {
    let text = PlanNode::Text(Read::Static(String::from("text"))).in_scope(&OUTER);
    assert!(matches!(text, PlanNode::Text(_)));

    let children = PlanNode::Children(Children::from(|| Ok(MountPlan::new(vec![element("view")]))))
        .in_scope(&OUTER);
    let PlanNode::Children(children) = children else {
        panic!("expected a children slot");
    };
    let nodes = roots(children.mount().expect("children"));
    assert!(scopes(&nodes[0]).is_empty());
}

#[test]
fn a_caller_sheet_on_a_component_reaches_its_root() {
    let child = component("Child", move || Ok(MountPlan::new(vec![element("view")])));
    let PlanNode::Component(child) = child.with_caller_sheet(tokens()) else {
        panic!("expected a component");
    };
    let nodes = roots((child.mount)().expect("child mounts"));
    assert_eq!(callers(&nodes[0]), vec![&["flex"][..]]);
}
