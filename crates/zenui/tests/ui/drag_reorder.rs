//! `DragReorder` 的指针拖拽、键盘替代、选择、取消、自动滚动与受控矩阵。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::{SnapshotAction, SnapshotState};
use zenui::style::vocabulary::Role;
use zenui::ui::{DragReorder, DragReorderOptions, ReorderItem, ReorderOrder, ReorderSelection};

const LABEL: &str = "Workflow steps";
const ROOT: Rect = Rect::new(0.0, 0.0, 300.0, 128.0);
const SHORT_ROOT: Rect = Rect::new(0.0, 0.0, 300.0, 64.0);
const ROW_HEIGHT: f32 = 32.0;

type OrderLog = Rc<RefCell<Vec<Vec<String>>>>;
type SelectionLog = Rc<RefCell<Vec<Option<String>>>>;

fn items() -> Vec<ReorderItem> {
    vec![
        ReorderItem::new("alpha", "Alpha"),
        ReorderItem::new("bravo", "Bravo"),
        ReorderItem::new("charlie", "Charlie"),
        ReorderItem::new("delta", "Delta"),
    ]
}

fn snapshot(runtime: &Runtime) -> zenui::presentation::PresentationSnapshot {
    runtime.presentation().expect("snapshot")
}

fn label_id(runtime: &Runtime, label: &str) -> NodeId {
    snapshot(runtime)
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn find_parent(node: &SnapshotNode, target: NodeId, parent: Option<NodeId>) -> Option<NodeId> {
    let SnapshotNode::Element(element) = node else {
        return None;
    };
    if element.id() == target {
        return parent;
    }
    element
        .children()
        .find_map(|child| find_parent(child, target, Some(element.id())))
}

fn parent_id(runtime: &Runtime, child: NodeId) -> NodeId {
    let presenting = snapshot(runtime);
    presenting
        .roots()
        .iter()
        .find_map(|root| find_parent(root, child, None))
        .unwrap_or_else(|| panic!("parent of {child:?}"))
}

fn handle_of(runtime: &Runtime, row: NodeId) -> NodeId {
    let presenting = snapshot(runtime);
    let element = presenting.node(row).expect("the row node");
    element
        .children()
        .find_map(|child| match child {
            SnapshotNode::Element(element) => Some(element.id()),
            SnapshotNode::Text(_) => None,
        })
        .expect("the row grip")
}

fn ordered_labels(runtime: &Runtime) -> Vec<String> {
    snapshot(runtime)
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::ListItem))
        .map(|element| element.label().unwrap_or_default().to_owned())
        .collect()
}

fn selected_label(runtime: &Runtime) -> Option<String> {
    snapshot(runtime)
        .elements()
        .find(|element| {
            element.semantics().role() == Some(Role::ListItem)
                && element.semantics().state(SnapshotState::Selected) == Some(true)
        })
        .and_then(|element| element.label().map(str::to_owned))
}

fn pointer_input(
    runtime: &Runtime,
    kind: PointerEventKind,
    x: f32,
    y: f32,
    path: Option<HitPath>,
    time: u64,
) -> PointerInput {
    if let Some(clock) = runtime.fake_clock() {
        clock.set(Duration::from_millis(time));
    }
    let mut input =
        PointerInput::new(kind, 1, PointerType::Mouse, Point::new(x, y)).with_hit_path(path);
    if matches!(kind, PointerEventKind::Down | PointerEventKind::Up) {
        input = input.with_button(Some(MouseButton::Primary)).with_buttons(
            if kind == PointerEventKind::Down {
                PointerButtons::new(true, false, false)
            } else {
                PointerButtons::NONE
            },
        );
    }
    input
}

fn press_handle(
    runtime: &mut Runtime,
    handle: NodeId,
    row: NodeId,
    root: NodeId,
    root_rect: Rect,
    y: f32,
    time: u64,
) {
    let path = HitPath::new(vec![
        HitLevel::new(handle, Rect::new(2.0, y - 8.0, 4.0, 16.0)),
        HitLevel::new(row, Rect::new(0.0, y - 16.0, 300.0, ROW_HEIGHT)),
        HitLevel::new(root, root_rect),
    ]);
    let input = pointer_input(runtime, PointerEventKind::Down, 8.0, y, Some(path), time);
    runtime.dispatch_pointer(input).expect("pointer down");
    runtime
        .dispatch_intent(Intent::press(handle, None))
        .expect("press intent");
}

fn press_row(runtime: &mut Runtime, row: NodeId, root: NodeId, root_rect: Rect, y: f32, time: u64) {
    let path = HitPath::new(vec![
        HitLevel::new(row, Rect::new(0.0, y - 16.0, 300.0, ROW_HEIGHT)),
        HitLevel::new(root, root_rect),
    ]);
    let input = pointer_input(runtime, PointerEventKind::Down, 8.0, y, Some(path), time);
    runtime.dispatch_pointer(input).expect("pointer down");
    runtime
        .dispatch_intent(Intent::press(row, None))
        .expect("press intent");
}

fn release_on_row(
    runtime: &mut Runtime,
    row: NodeId,
    root: NodeId,
    root_rect: Rect,
    y: f32,
    time: u64,
) {
    let path = HitPath::new(vec![
        HitLevel::new(row, Rect::new(0.0, y - 16.0, 300.0, ROW_HEIGHT)),
        HitLevel::new(root, root_rect),
    ]);
    let input = pointer_input(runtime, PointerEventKind::Up, 8.0, y, Some(path), time);
    runtime.dispatch_pointer(input).expect("pointer up");
}

fn move_to(runtime: &mut Runtime, y: f32, time: u64) {
    let input = pointer_input(runtime, PointerEventKind::Move, 8.0, y, None, time);
    runtime.dispatch_pointer(input).expect("pointer move");
}

fn release(runtime: &mut Runtime, y: f32, time: u64) {
    let input = pointer_input(runtime, PointerEventKind::Up, 8.0, y, None, time);
    runtime.dispatch_pointer(input).expect("pointer up");
}

fn reorder(options: DragReorderOptions) -> (Runtime, OrderLog, SelectionLog) {
    let orders: OrderLog = Rc::new(RefCell::new(Vec::new()));
    let selections: SelectionLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let orders = Rc::clone(&orders);
        let selections = Rc::clone(&selections);
        runtime
            .mount(move || {
                DragReorder::builder()
                    .items(items())
                    .order(ReorderOrder::from(Vec::<String>::new()))
                    .selected(ReorderSelection::from(Option::<String>::None))
                    .label(LABEL)
                    .on_reorder(move |next: Vec<String>, _| orders.borrow_mut().push(next))
                    .on_select(move |key: Option<String>, _| selections.borrow_mut().push(key))
                    .options(options)
                    .mount()
            })
            .expect("mount reorder");
    }
    (runtime, orders, selections)
}

#[test]
fn the_list_publishes_list_items_and_a_single_selection_contract() {
    let (runtime, _, _) = reorder(DragReorderOptions::default());
    let presenting = snapshot(&runtime);
    let list = presenting.find_label(LABEL).expect("the list");
    assert_eq!(list.semantics().role(), Some(Role::List));
    assert_eq!(
        list.semantics().state(SnapshotState::MultiSelectable),
        Some(false)
    );
    let rows: Vec<_> = presenting
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::ListItem))
        .collect();
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert_eq!(row.semantics().state(SnapshotState::Selected), Some(false));
        assert!(row.semantics().has_action(SnapshotAction::Click));
    }
    assert_eq!(
        ordered_labels(&runtime),
        ["Alpha", "Bravo", "Charlie", "Delta"]
    );
}

#[test]
fn a_handle_drag_previews_then_commits_one_order() {
    let (mut runtime, orders, _) = reorder(DragReorderOptions::default());
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    let handle = handle_of(&runtime, alpha);

    press_handle(&mut runtime, handle, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 100);
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Charlie", "Alpha", "Delta"],
        "the live preview reorders the slots before release"
    );
    let indicator_heights = snapshot(&runtime)
        .elements()
        .filter(|element| {
            element.styles().iter().any(|style| {
                style.property() == Property::Height && style.value() == StyleValue::Length(px(2.0))
            })
        })
        .count();
    assert_eq!(indicator_heights, 1, "exactly one drop indicator is open");
    assert!(orders.borrow().is_empty(), "the preview does not commit");

    release(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 200);
    assert_eq!(
        orders.borrow().as_slice(),
        [vec![
            String::from("bravo"),
            String::from("charlie"),
            String::from("alpha"),
            String::from("delta")
        ]],
        "release commits exactly one order"
    );
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Charlie", "Alpha", "Delta"]
    );
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Alpha")),
        "focus follows the moved item"
    );
}

#[test]
fn a_below_threshold_press_does_not_reorder_or_commit() {
    let (mut runtime, orders, selections) = reorder(DragReorderOptions::new().handle(false));
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);

    press_row(&mut runtime, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 12.0, 50);
    release_on_row(&mut runtime, alpha, root, ROOT, 12.0, 100);
    assert_eq!(
        ordered_labels(&runtime),
        ["Alpha", "Bravo", "Charlie", "Delta"]
    );
    assert!(orders.borrow().is_empty(), "no drag commit");
    assert_eq!(
        selections.borrow().as_slice(),
        [Some(String::from("alpha"))],
        "the un-dragged press remains a click candidate"
    );
    assert_eq!(selected_label(&runtime), Some(String::from("Alpha")));
}

#[test]
fn a_pointer_drag_without_a_handle_reorders_the_row() {
    let (mut runtime, orders, _) = reorder(DragReorderOptions::new().handle(false));
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);

    press_row(&mut runtime, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 100);
    release(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 200);
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Charlie", "Alpha", "Delta"]
    );
    assert_eq!(orders.borrow().len(), 1);
}

#[test]
fn cancelling_a_drag_restores_the_committed_order() {
    let (mut runtime, orders, _) = reorder(DragReorderOptions::default());
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    let handle = handle_of(&runtime, alpha);

    press_handle(&mut runtime, handle, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 100);
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Charlie", "Alpha", "Delta"]
    );

    runtime.blur_node(alpha).expect("blur the dragged row");
    assert_eq!(
        ordered_labels(&runtime),
        ["Alpha", "Bravo", "Charlie", "Delta"],
        "cancel drops the preview"
    );
    release(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 200);
    assert!(
        orders.borrow().is_empty(),
        "a cancelled drag commits nothing"
    );
}

#[test]
fn keyboard_moves_focus_reorders_and_skips_disabled_items() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let orders: OrderLog = Rc::new(RefCell::new(Vec::new()));
    {
        let orders = Rc::clone(&orders);
        runtime
            .mount(move || {
                DragReorder::builder()
                    .items(vec![
                        ReorderItem::new("alpha", "Alpha"),
                        ReorderItem::new("bravo", "Bravo").disabled(true),
                        ReorderItem::new("charlie", "Charlie"),
                        ReorderItem::new("delta", "Delta"),
                    ])
                    .order(ReorderOrder::from(Vec::<String>::new()))
                    .selected(ReorderSelection::from(Option::<String>::None))
                    .label(LABEL)
                    .on_reorder(move |next: Vec<String>, _| orders.borrow_mut().push(next))
                    .on_select(|_key: Option<String>, _| {})
                    .options(DragReorderOptions::default())
                    .mount()
            })
            .expect("mount reorder");
    }
    let alpha = label_id(&runtime, "Alpha");
    let charlie = label_id(&runtime, "Charlie");
    runtime.focus_node(alpha).expect("focus alpha");

    runtime
        .dispatch_intent(Intent::keydown(alpha, Key::ArrowDown, Modifiers::default()))
        .expect("down");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Charlie")),
        "the disabled Bravo row is skipped"
    );

    runtime
        .dispatch_intent(Intent::keydown(charlie, Key::Home, Modifiers::default()))
        .expect("home");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Alpha"))
    );

    runtime
        .dispatch_intent(Intent::keydown_with(
            alpha,
            Key::ArrowDown,
            Code::Other(0),
            Modifiers::new(false, true, false, false),
            false,
        ))
        .expect("ctrl down");
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Charlie", "Alpha", "Delta"],
        "Ctrl+ArrowDown moves past the disabled neighbour"
    );
    assert_eq!(
        orders.borrow().as_slice(),
        [vec![
            String::from("bravo"),
            String::from("charlie"),
            String::from("alpha"),
            String::from("delta")
        ]]
    );
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Alpha")),
        "focus follows the keyboard move"
    );

    runtime
        .dispatch_intent(Intent::keydown(charlie, Key::End, Modifiers::default()))
        .expect("end");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from("Delta"))
    );
    let delta = label_id(&runtime, "Delta");
    runtime
        .dispatch_intent(Intent::keydown(delta, Key::Space, Modifiers::default()))
        .expect("space");
    assert_eq!(selected_label(&runtime), Some(String::from("Delta")));
}

#[test]
fn typeahead_accumulates_letters_cycles_repeats_and_never_selects() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let selections: SelectionLog = Rc::new(RefCell::new(Vec::new()));
    {
        let selections = Rc::clone(&selections);
        runtime
            .mount(move || {
                DragReorder::builder()
                    .items(vec![
                        ReorderItem::new("cat", "Cat"),
                        ReorderItem::new("car", "Car"),
                        ReorderItem::new("dog", "Dog"),
                    ])
                    .order(ReorderOrder::from(Vec::<String>::new()))
                    .selected(ReorderSelection::from(Option::<String>::None))
                    .label(LABEL)
                    .on_reorder(|_next: Vec<String>, _| {})
                    .on_select(move |key: Option<String>, _| selections.borrow_mut().push(key))
                    .options(DragReorderOptions::default())
                    .mount()
            })
            .expect("mount reorder");
    }
    let cat = label_id(&runtime, "Cat");
    runtime.focus_node(cat).expect("focus cat");
    let focused = |runtime: &Runtime| runtime.focused().and_then(|focus| focus.label);

    for character in ['c', 'a'] {
        runtime
            .dispatch_intent(Intent::keydown(
                cat,
                Key::Character(character),
                Modifiers::default(),
            ))
            .expect("type");
    }
    assert_eq!(focused(&runtime), Some(String::from("Cat")));

    runtime
        .dispatch_intent(Intent::keydown(
            cat,
            Key::Character('r'),
            Modifiers::default(),
        ))
        .expect("type");
    assert_eq!(
        focused(&runtime),
        Some(String::from("Car")),
        "the accumulated query narrows to the row starting with it"
    );

    runtime
        .fake_clock()
        .expect("fake clock")
        .advance(Duration::from_millis(600));
    runtime
        .dispatch_intent(Intent::keydown(
            label_id(&runtime, "Car"),
            Key::Character('c'),
            Modifiers::default(),
        ))
        .expect("type");
    assert_eq!(
        focused(&runtime),
        Some(String::from("Cat")),
        "the query restarts after the timeout"
    );
    runtime
        .dispatch_intent(Intent::keydown(
            label_id(&runtime, "Cat"),
            Key::Character('c'),
            Modifiers::default(),
        ))
        .expect("type");
    assert_eq!(
        focused(&runtime),
        Some(String::from("Car")),
        "a repeated character cycles through the matching rows"
    );
    assert!(
        selections.borrow().is_empty(),
        "typeahead moves focus without selecting"
    );
}

#[test]
fn a_controlled_order_accepts_or_ignores_reorder_proposals() {
    #[component]
    fn ControlledReorder(converge: bool, orders: OrderLog) -> MountResult<MountPlan> {
        let order = signal(vec![
            String::from("alpha"),
            String::from("bravo"),
            String::from("charlie"),
            String::from("delta"),
        ]);
        view! {
            <view>
                <DragReorder
                    items={items()}
                    order={order}
                    selected={ReorderSelection::from(Option::<String>::None)}
                    label={LABEL}
                    on_reorder={move |next: Vec<String>, _| {
                        orders.borrow_mut().push(next.clone());
                        if converge {
                            order.set(next);
                        }
                    }}
                    on_select={|_key: Option<String>, _| {}}
                    options={DragReorderOptions::default()}
                />
                <button
                    aria:label="Set external"
                    on:click={move |_| order.set(vec![
                        String::from("delta"),
                        String::from("charlie"),
                        String::from("bravo"),
                        String::from("alpha"),
                    ])}
                >"Reverse"</button>
            </view>
        }
    }

    fn mount_controlled(converge: bool) -> (Runtime, OrderLog) {
        let orders: OrderLog = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = Runtime::with_clock(FakeClock::new());
        {
            let orders = Rc::clone(&orders);
            runtime
                .mount(move || {
                    view! { <ControlledReorder converge={converge} orders={orders} /> }
                })
                .expect("mount");
        }
        (runtime, orders)
    }

    let (mut runtime, orders) = mount_controlled(true);
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    let handle = handle_of(&runtime, alpha);
    press_handle(&mut runtime, handle, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 10.0 + ROW_HEIGHT, 100);
    release(&mut runtime, 10.0 + ROW_HEIGHT, 200);
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Alpha", "Charlie", "Delta"]
    );
    assert_eq!(orders.borrow().len(), 1);

    runtime
        .click_node(label_id(&runtime, "Set external"))
        .expect("external write");
    assert_eq!(
        ordered_labels(&runtime),
        ["Delta", "Charlie", "Bravo", "Alpha"]
    );
    assert_eq!(
        orders.borrow().len(),
        1,
        "external writes are not proposals"
    );

    let (mut runtime, orders) = mount_controlled(false);
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    let handle = handle_of(&runtime, alpha);
    press_handle(&mut runtime, handle, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 10.0 + ROW_HEIGHT, 100);
    release(&mut runtime, 10.0 + ROW_HEIGHT, 200);
    assert_eq!(
        ordered_labels(&runtime),
        ["Alpha", "Bravo", "Charlie", "Delta"],
        "the external order stays authoritative"
    );
    assert_eq!(orders.borrow().len(), 1);
}

#[test]
fn controlled_selection_accepts_and_ignores_proposals() {
    #[component]
    fn ControlledSelection(converge: bool, keys: SelectionLog) -> MountResult<MountPlan> {
        let selected = signal(None::<String>);
        view! {
            <view>
                <DragReorder
                    items={items()}
                    order={ReorderOrder::from(Vec::<String>::new())}
                    selected={selected}
                    label={LABEL}
                    on_reorder={|_order: Vec<String>, _| {}}
                    on_select={move |key: Option<String>, _| {
                        keys.borrow_mut().push(key.clone());
                        if converge {
                            selected.set(key);
                        }
                    }}
                    options={DragReorderOptions::new().handle(false)}
                />
                <button
                    aria:label="Select external"
                    on:click={move |_| selected.set(Some(String::from("delta")))}
                >"Select"</button>
            </view>
        }
    }

    fn mount_selection(converge: bool) -> (Runtime, SelectionLog) {
        let keys: SelectionLog = Rc::new(RefCell::new(Vec::new()));
        let mut runtime = Runtime::with_clock(FakeClock::new());
        {
            let keys = Rc::clone(&keys);
            runtime
                .mount(move || {
                    view! { <ControlledSelection converge={converge} keys={keys} /> }
                })
                .expect("mount");
        }
        (runtime, keys)
    }

    let (mut runtime, keys) = mount_selection(true);
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    press_row(&mut runtime, alpha, root, ROOT, 10.0, 0);
    release_on_row(&mut runtime, alpha, root, ROOT, 10.0, 100);
    assert_eq!(selected_label(&runtime), Some(String::from("Alpha")));
    assert_eq!(keys.borrow().as_slice(), [Some(String::from("alpha"))]);
    runtime
        .click_node(label_id(&runtime, "Select external"))
        .expect("external selection");
    assert_eq!(selected_label(&runtime), Some(String::from("Delta")));
    assert_eq!(keys.borrow().len(), 1, "external writes are not proposals");

    let (mut runtime, keys) = mount_selection(false);
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    press_row(&mut runtime, alpha, root, ROOT, 10.0, 0);
    release_on_row(&mut runtime, alpha, root, ROOT, 10.0, 100);
    assert_eq!(
        selected_label(&runtime),
        None,
        "the external selection stays authoritative"
    );
    assert_eq!(keys.borrow().as_slice(), [Some(String::from("alpha"))]);
}

#[test]
fn auto_scroll_at_the_bottom_edge_advances_the_drop_target() {
    let (mut runtime, orders, _) = reorder(
        DragReorderOptions::default()
            .row_height(ROW_HEIGHT)
            .max_height(px(64.0))
            .edge_zone(24.0)
            .max_scroll_step(24.0),
    );
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    let handle = handle_of(&runtime, alpha);

    press_handle(&mut runtime, handle, alpha, root, SHORT_ROOT, 10.0, 0);
    // 指针进入底部边带；每采样一次行为给出一个增量，累计偏移推动目标下标。
    move_to(&mut runtime, 60.0, 100);
    move_to(&mut runtime, 60.0, 200);
    move_to(&mut runtime, 60.0, 300);
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Charlie", "Delta", "Alpha"],
        "auto-scroll moves the dragged row to the end"
    );
    release(&mut runtime, 60.0, 400);
    assert_eq!(
        orders.borrow().as_slice(),
        [vec![
            String::from("bravo"),
            String::from("charlie"),
            String::from("delta"),
            String::from("alpha")
        ]]
    );
}

#[test]
fn a_disabled_list_rejects_drag_keyboard_and_clicks() {
    let (mut runtime, orders, selections) =
        reorder(DragReorderOptions::new().handle(false).disabled(true));
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    press_row(&mut runtime, alpha, root, ROOT, 10.0, 0);
    move_to(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 100);
    release(&mut runtime, 10.0 + 2.0 * ROW_HEIGHT, 200);
    runtime.click_node(alpha).expect("click");
    runtime
        .dispatch_intent(Intent::keydown_with(
            alpha,
            Key::ArrowDown,
            Code::Other(0),
            Modifiers::new(false, true, false, false),
            false,
        ))
        .expect("key");
    assert_eq!(
        ordered_labels(&runtime),
        ["Alpha", "Bravo", "Charlie", "Delta"]
    );
    assert!(orders.borrow().is_empty());
    assert!(selections.borrow().is_empty());
    assert!(
        snapshot(&runtime)
            .elements()
            .all(|element| { element.label() != Some("Alpha") || element.disabled() })
    );
}

#[test]
fn drag_reorder_change_details_report_reason_source_and_honour_cancel() {
    use std::cell::Cell;
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource};

    type OrderSeen = Rc<RefCell<Vec<(Vec<String>, ChangeReason, ChangeSource)>>>;
    type SelectSeen = Rc<RefCell<Vec<(Option<String>, ChangeReason, ChangeSource)>>>;

    let orders: OrderSeen = Rc::new(RefCell::new(Vec::new()));
    let selections: SelectSeen = Rc::new(RefCell::new(Vec::new()));
    let cancel_order = Rc::new(Cell::new(false));
    let cancel_select = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let orders = Rc::clone(&orders);
            let selections = Rc::clone(&selections);
            let cancel_order = Rc::clone(&cancel_order);
            let cancel_select = Rc::clone(&cancel_select);
            move || {
                view! {
                    <DragReorder
                        items={items()}
                        order={ReorderOrder::Uncontrolled(vec![
                            String::from("alpha"),
                            String::from("bravo"),
                            String::from("charlie"),
                            String::from("delta"),
                        ])}
                        selected={ReorderSelection::Uncontrolled(None)}
                        label={LABEL}
                        options={DragReorderOptions::new().handle(false)}
                        on_select={move |key: Option<String>, details: ChangeDetails| {
                            selections.borrow_mut().push((
                                key,
                                details.reason(),
                                details.source(),
                            ));
                            if cancel_select.get() {
                                details.cancel();
                            }
                        }}
                        on_reorder={move |next: Vec<String>, details: ChangeDetails| {
                            orders
                                .borrow_mut()
                                .push((next, details.reason(), details.source()));
                            if cancel_order.get() {
                                details.cancel();
                            }
                        }}
                    />
                }
            }
        })
        .expect("mount drag reorder");

    // 1. 点击选中 -> ItemPress + Mouse；取消后保持选中。
    let alpha = label_id(&runtime, "Alpha");
    runtime.click_node(alpha).expect("select alpha");
    cancel_select.set(true);
    let bravo = label_id(&runtime, "Bravo");
    runtime.click_node(bravo).expect("canceled select bravo");
    assert_eq!(selected_label(&runtime).as_deref(), Some("Alpha"));

    // 2. 键盘 Ctrl+ArrowDown 重排 -> MoveKey + Keyboard；取消后保持原序。
    let alpha = label_id(&runtime, "Alpha");
    runtime.focus_node(alpha).expect("focus alpha");
    runtime
        .dispatch_intent(Intent::keydown_with(
            alpha,
            Key::ArrowDown,
            Code::Other(0),
            Modifiers::new(false, true, false, false),
            false,
        ))
        .expect("move down");
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Alpha", "Charlie", "Delta"]
    );
    cancel_order.set(true);
    let alpha = label_id(&runtime, "Alpha");
    let root = parent_id(&runtime, alpha);
    press_row(&mut runtime, alpha, root, ROOT, 42.0, 0);
    move_to(&mut runtime, 106.0, 100);
    release(&mut runtime, 106.0, 200);
    assert_eq!(
        ordered_labels(&runtime),
        ["Bravo", "Alpha", "Charlie", "Delta"],
        "canceled drag drop must keep existing order"
    );

    assert_eq!(
        *selections.borrow(),
        vec![
            (
                Some(String::from("alpha")),
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
            (
                Some(String::from("bravo")),
                ChangeReason::ItemPress,
                ChangeSource::Virtual
            ),
        ]
    );
    assert_eq!(
        *orders.borrow(),
        vec![
            (
                vec![
                    "bravo".into(),
                    "alpha".into(),
                    "charlie".into(),
                    "delta".into()
                ],
                ChangeReason::MoveKey,
                ChangeSource::Keyboard
            ),
            (
                vec![
                    "bravo".into(),
                    "charlie".into(),
                    "delta".into(),
                    "alpha".into()
                ],
                ChangeReason::Drag,
                ChangeSource::Mouse
            ),
        ]
    );
}
