//! `DragReorder` 挂载计划的单元测试：顺序规整、选择、禁用与选项校验。

#![allow(unused_braces)]

use zenui_presentation::{SnapshotAction, SnapshotState};
use zenui_runtime::Runtime;
use zenui_style::vocabulary::Role;

use super::{DragReorder, DragReorderOptions, ReorderItem, ReorderOrder, ReorderSelection};

const LABEL: &str = "Workflow steps";

fn items() -> Vec<ReorderItem> {
    vec![
        ReorderItem::new("draft", "Draft"),
        ReorderItem::new("review", "Review").disabled(true),
        ReorderItem::new("done", "Done"),
    ]
}

fn mount(order: ReorderOrder, selected: ReorderSelection, options: DragReorderOptions) -> Runtime {
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            DragReorder::builder()
                .items(items())
                .order(order)
                .selected(selected)
                .label(LABEL)
                .on_reorder(|_order: Vec<String>, _| {})
                .on_select(|_key: Option<String>, _| {})
                .options(options)
                .mount()
        })
        .expect("mount reorder");
    runtime
}

fn listed_labels(runtime: &Runtime) -> Vec<String> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::ListItem))
        .map(|element| element.label().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn the_list_publishes_a_single_selection_list_contract() {
    let runtime = mount(
        ReorderOrder::from(vec!["a", "b"]),
        ReorderSelection::from("done"),
        DragReorderOptions::default(),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let list = snapshot.find_label(LABEL).expect("the list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    let selected = snapshot
        .elements()
        .find(|element| element.label() == Some("Done"))
        .expect("the done row");
    assert_eq!(
        selected.semantics().state(SnapshotState::Selected),
        Some(true)
    );
    assert!(selected.semantics().has_action(SnapshotAction::Click));
    let disabled = snapshot
        .elements()
        .find(|element| element.label() == Some("Review"))
        .expect("the review row");
    assert!(disabled.disabled());
    assert_eq!(
        disabled.semantics().state(SnapshotState::Selected),
        Some(false)
    );
}

#[test]
fn unknown_and_missing_order_keys_normalize_to_a_permutation() {
    let runtime = mount(
        ReorderOrder::from(vec!["done", "missing", "done"]),
        ReorderSelection::from(Option::<String>::None),
        DragReorderOptions::default(),
    );
    assert_eq!(listed_labels(&runtime), ["Done", "Draft", "Review"]);
}

#[test]
fn an_unknown_selection_key_becomes_no_selection() {
    let runtime = mount(
        ReorderOrder::from(Vec::<String>::new()),
        ReorderSelection::from("missing"),
        DragReorderOptions::default(),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    assert!(
        snapshot
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::ListItem))
            .all(|element| element.semantics().state(SnapshotState::Selected) == Some(false))
    );
}

#[test]
fn an_empty_item_list_mounts_an_empty_named_list() {
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            DragReorder::builder()
                .items(Vec::new())
                .order(ReorderOrder::from(Vec::<String>::new()))
                .selected(ReorderSelection::from(Option::<String>::None))
                .label(LABEL)
                .on_reorder(|_order: Vec<String>, _| {})
                .on_select(|_key: Option<String>, _| {})
                .options(DragReorderOptions::default())
                .mount()
        })
        .expect("mount empty reorder");
    let snapshot = runtime.presentation().expect("snapshot");
    let list = snapshot.find_label(LABEL).expect("the list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        snapshot
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::ListItem))
            .count(),
        0
    );
}

#[test]
fn duplicate_item_keys_are_rejected_at_mount() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(move || {
        DragReorder::builder()
            .items(vec![
                ReorderItem::new("a", "A"),
                ReorderItem::new("a", "Other A"),
            ])
            .order(ReorderOrder::from(Vec::<String>::new()))
            .selected(ReorderSelection::from(Option::<String>::None))
            .label(LABEL)
            .on_reorder(|_order: Vec<String>, _| {})
            .on_select(|_key: Option<String>, _| {})
            .options(DragReorderOptions::default())
            .mount()
    });
    assert!(result.is_err());
}

#[test]
fn an_empty_label_or_item_label_is_rejected_at_mount() {
    for label in ["", "   "] {
        let mut runtime = Runtime::new();
        let result = runtime.mount(move || {
            DragReorder::builder()
                .items(vec![ReorderItem::new("a", label)])
                .order(ReorderOrder::from(Vec::<String>::new()))
                .selected(ReorderSelection::from(Option::<String>::None))
                .label(LABEL)
                .on_reorder(|_order: Vec<String>, _| {})
                .on_select(|_key: Option<String>, _| {})
                .options(DragReorderOptions::default())
                .mount()
        });
        assert!(result.is_err());
    }
}

#[test]
fn the_first_enabled_item_is_the_initial_tab_stop() {
    let runtime = mount(
        ReorderOrder::from(vec!["review", "done", "draft"]),
        ReorderSelection::from(Option::<String>::None),
        DragReorderOptions::default(),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let done = snapshot
        .elements()
        .find(|element| element.label() == Some("Done"))
        .expect("the done row");
    assert_eq!(
        done.attr("tab-index")
            .and_then(zenui_presentation::SnapshotAttr::as_bool),
        Some(true),
        "the disabled review row is skipped"
    );
}
