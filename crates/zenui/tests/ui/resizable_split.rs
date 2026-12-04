//! `ResizableSplit` 的指针、键盘、RTL、垂直、取消、受控与语义矩阵。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::{SnapshotAction, SnapshotOrientation, SnapshotState};
use zenui::style::Direction;
use zenui::style::vocabulary::Role;
use zenui::ui::{ResizableSplit, SplitOptions, SplitOrientation, SplitRatio};

const LABEL: &str = "Resize panes";
const ROOT: Rect = Rect::new(0.0, 0.0, 400.0, 200.0);
const DIVIDER: Rect = Rect::new(197.0, 0.0, 6.0, 200.0);
const VERTICAL_ROOT: Rect = Rect::new(0.0, 0.0, 200.0, 400.0);
const VERTICAL_DIVIDER: Rect = Rect::new(0.0, 197.0, 200.0, 6.0);

type NumberLog = Rc<RefCell<Vec<f32>>>;

fn hit_path(divider: NodeId, divider_rect: Rect, root: NodeId, root_rect: Rect) -> HitPath {
    HitPath::new(vec![
        HitLevel::new(divider, divider_rect),
        HitLevel::new(root, root_rect),
    ])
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

fn value_of(runtime: &Runtime, label: &str) -> String {
    snapshot(runtime)
        .find_label(label)
        .and_then(|element| element.text_value())
        .unwrap_or_else(|| panic!("value of `{label}`"))
        .to_owned()
}

fn ratio_value(runtime: &Runtime) -> f32 {
    value_of(runtime, LABEL)
        .parse::<f32>()
        .expect("numeric value")
}

/// 按下分隔条并派发 press intent，与真实宿主一致。
fn press(
    runtime: &mut Runtime,
    divider: NodeId,
    root: NodeId,
    rect: Rect,
    x: f32,
    y: f32,
    time: u64,
) {
    let path = hit_path(divider, DIVIDER, root, rect);
    let input = pointer_input(runtime, PointerEventKind::Down, x, y, Some(path), time);
    runtime.dispatch_pointer(input).expect("pointer down");
    runtime
        .dispatch_intent(Intent::press(divider, None))
        .expect("press intent");
}

fn press_vertical(runtime: &mut Runtime, divider: NodeId, root: NodeId, x: f32, y: f32, time: u64) {
    let path = hit_path(divider, VERTICAL_DIVIDER, root, VERTICAL_ROOT);
    let input = pointer_input(runtime, PointerEventKind::Down, x, y, Some(path), time);
    runtime.dispatch_pointer(input).expect("pointer down");
    runtime
        .dispatch_intent(Intent::press(divider, None))
        .expect("press intent");
}

fn move_to(runtime: &mut Runtime, x: f32, y: f32, time: u64) {
    let input = pointer_input(runtime, PointerEventKind::Move, x, y, None, time);
    runtime.dispatch_pointer(input).expect("pointer move");
}

fn release(runtime: &mut Runtime, x: f32, y: f32, time: u64) {
    let input = pointer_input(runtime, PointerEventKind::Up, x, y, None, time);
    runtime.dispatch_pointer(input).expect("pointer up");
}

fn split(ratio: SplitRatio, options: SplitOptions, changes: NumberLog, ends: NumberLog) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            ResizableSplit::builder()
                .label(LABEL)
                .ratio(ratio)
                .start(|| {
                    view! {
                        <text>"Start pane"</text>
                    }
                })
                .end(|| {
                    view! {
                        <text>"End pane"</text>
                    }
                })
                .on_change(move |ratio: f32| changes.borrow_mut().push(ratio))
                .on_change_end(move |ratio: f32| ends.borrow_mut().push(ratio))
                .options(options)
                .mount()
        })
        .expect("mount split");
    runtime
}

fn plain(options: SplitOptions) -> (Runtime, NumberLog, NumberLog) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let ends = Rc::new(RefCell::new(Vec::new()));
    (
        split(0.5.into(), options, Rc::clone(&changes), Rc::clone(&ends)),
        changes,
        ends,
    )
}

#[test]
fn the_divider_publishes_separator_range_value_semantics() {
    let (runtime, _, _) = plain(SplitOptions::default());
    let presenting = snapshot(&runtime);
    let divider = presenting.find_label(LABEL).expect("the divider");
    assert_eq!(divider.semantics().role(), Some(Role::Separator));
    assert_eq!(divider.text_value(), Some("50"));
    let range = divider.semantics().value_range().expect("range semantics");
    assert_eq!(
        (range.min(), range.max(), range.step()),
        (Some(0.0), Some(100.0), Some(5.0))
    );
    assert_eq!(
        divider.semantics().orientation(),
        Some(SnapshotOrientation::Vertical),
        "a horizontal split publishes a vertical divider"
    );
    assert!(divider.semantics().has_action(SnapshotAction::Input));
    assert!(!divider.disabled());
    assert_eq!(
        divider.semantics().state(SnapshotState::ReadOnly),
        Some(false)
    );
}

#[test]
fn a_horizontal_drag_maps_pointer_translation_to_the_start_pane_ratio() {
    let (mut runtime, changes, ends) = plain(SplitOptions::default());
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 300.0, 50.0, 100);
    assert_eq!(ratio_value(&runtime), 75.0);
    move_to(&mut runtime, 100.0, 50.0, 200);
    assert_eq!(ratio_value(&runtime), 25.0);
    release(&mut runtime, 100.0, 50.0, 300);

    assert_eq!(*changes.borrow(), [0.75, 0.25]);
    assert_eq!(*ends.borrow(), [0.25], "one end per pointer gesture");
}

#[test]
fn min_and_max_ratios_clamp_pointer_and_keyboard_input() {
    let (mut runtime, changes, _) = plain(
        SplitOptions::default()
            .min_ratio(0.2)
            .max_ratio(0.8)
            .step(0.1),
    );
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 390.0, 50.0, 100);
    assert_eq!(ratio_value(&runtime), 80.0);
    move_to(&mut runtime, 10.0, 50.0, 200);
    assert_eq!(ratio_value(&runtime), 20.0);
    release(&mut runtime, 10.0, 50.0, 300);

    runtime.keydown_node(divider, Key::End).expect("end");
    assert_eq!(ratio_value(&runtime), 80.0);
    runtime.keydown_node(divider, Key::Home).expect("home");
    assert_eq!(ratio_value(&runtime), 20.0);
    assert_eq!(
        *changes.borrow(),
        [0.8, 0.2, 0.8, 0.2],
        "clamped repeats do not emit"
    );
}

#[test]
fn a_vertical_split_reads_the_y_axis_and_reports_a_horizontal_divider() {
    let (mut runtime, changes, ends) =
        plain(SplitOptions::default().orientation(SplitOrientation::Vertical));
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);
    assert_eq!(
        snapshot(&runtime)
            .find_label(LABEL)
            .and_then(|element| element.semantics().orientation()),
        Some(SnapshotOrientation::Horizontal)
    );

    press_vertical(&mut runtime, divider, root, 100.0, 400.0, 0);
    move_to(&mut runtime, 100.0, 500.0, 100);
    assert_eq!(ratio_value(&runtime), 75.0);
    move_to(&mut runtime, 100.0, 300.0, 200);
    assert_eq!(ratio_value(&runtime), 25.0);
    release(&mut runtime, 100.0, 300.0, 300);

    runtime.keydown_node(divider, Key::ArrowUp).expect("up");
    assert_eq!(ratio_value(&runtime), 20.0, "ArrowUp shrinks the top pane");
    runtime.keydown_node(divider, Key::ArrowDown).expect("down");
    assert_eq!(ratio_value(&runtime), 25.0);
    runtime.keydown_node(divider, Key::ArrowLeft).expect("left");
    assert_eq!(ratio_value(&runtime), 25.0, "horizontal arrows are ignored");
    assert_eq!(*changes.borrow(), [0.75, 0.25, 0.2, 0.25]);
    assert_eq!(*ends.borrow(), [0.25, 0.2, 0.25]);
}

#[test]
fn an_rtl_split_reverses_horizontal_pointer_and_arrow_mapping() {
    let (mut runtime, _, _) = plain(SplitOptions::default().direction(Direction::Rtl));
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 300.0, 50.0, 100);
    assert_eq!(
        ratio_value(&runtime),
        25.0,
        "moving right shrinks the start"
    );
    move_to(&mut runtime, 100.0, 50.0, 200);
    assert_eq!(ratio_value(&runtime), 75.0);
    release(&mut runtime, 100.0, 50.0, 300);

    runtime
        .keydown_node(divider, Key::ArrowRight)
        .expect("right");
    assert_eq!(ratio_value(&runtime), 70.0, "ArrowRight decreases");
    runtime.keydown_node(divider, Key::ArrowLeft).expect("left");
    assert_eq!(ratio_value(&runtime), 75.0);
}

#[test]
fn cancelling_a_drag_restores_the_press_time_ratio() {
    let (mut runtime, changes, ends) = plain(SplitOptions::default());
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 300.0, 50.0, 100);
    assert_eq!(ratio_value(&runtime), 75.0);

    runtime.blur_node(divider).expect("blur the divider");
    assert_eq!(ratio_value(&runtime), 50.0, "the drag is cancelled");
    assert_eq!(*changes.borrow(), [0.75, 0.5]);
    assert!(
        ends.borrow().is_empty(),
        "a cancelled gesture has no end callback"
    );

    // 捕获已释放：后续移动不再改变比例。
    move_to(&mut runtime, 350.0, 50.0, 200);
    assert_eq!(ratio_value(&runtime), 50.0);
}

#[test]
fn a_double_click_resets_to_the_configured_ratio() {
    let (mut runtime, changes, ends) = plain(
        SplitOptions::default()
            .min_ratio(0.1)
            .max_ratio(0.9)
            .reset_ratio(0.25),
    );
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 350.0, 50.0, 100);
    release(&mut runtime, 350.0, 50.0, 200);
    assert_eq!(ratio_value(&runtime), 87.5);

    let path = hit_path(divider, DIVIDER, root, ROOT);
    for (time, kind) in [
        (300, PointerEventKind::Down),
        (400, PointerEventKind::Up),
        (500, PointerEventKind::Down),
        (600, PointerEventKind::Up),
    ] {
        let input = pointer_input(&runtime, kind, 200.0, 50.0, Some(path.clone()), time);
        runtime
            .dispatch_pointer(input)
            .expect("double click sequence");
    }
    assert_eq!(ratio_value(&runtime), 25.0);
    assert_eq!(changes.borrow().last().copied(), Some(0.25));
    assert_eq!(ends.borrow().last().copied(), Some(0.25));

    runtime.keydown_node(divider, Key::End).expect("end");
    assert_eq!(ratio_value(&runtime), 90.0);
    runtime
        .keydown_node(divider, Key::Enter)
        .expect("enter reset");
    assert_eq!(
        ratio_value(&runtime),
        25.0,
        "Enter is the keyboard alternative to double-click reset"
    );
}

#[component]
fn ControlledSplit(converge: bool, proposals: NumberLog) -> MountResult<MountPlan> {
    let ratio = signal(0.5f32);
    view! {
        <view>
            <ResizableSplit
                label={LABEL}
                ratio={ratio}
                start={|| view! { <text>"Controlled start"</text> }}
                end={|| view! { <text>"Controlled end"</text> }}
                on_change={move |next: f32| {
                    proposals.borrow_mut().push(next);
                    if converge {
                        ratio.set(next);
                    }
                }}
                on_change_end={|_ratio: f32| {}}
                options={SplitOptions::default()}
            />
            <button aria:label="Set external" on:click={move |_| ratio.set(0.125)}>"Set"</button>
        </view>
    }
}

fn controlled(converge: bool) -> (Runtime, NumberLog) {
    let proposals: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let proposals = Rc::clone(&proposals);
        runtime
            .mount(move || view! { <ControlledSplit converge={converge} proposals={proposals} /> })
            .expect("mount");
    }
    (runtime, proposals)
}

#[test]
fn a_controlled_split_converges_when_the_application_accepts_proposals() {
    let (mut runtime, proposals) = controlled(true);
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 300.0, 50.0, 100);
    release(&mut runtime, 300.0, 50.0, 200);
    assert_eq!(ratio_value(&runtime), 75.0);
    assert_eq!(*proposals.borrow(), [0.75]);

    // 受控模式下取消也经 on_change 提议按下时的值。
    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 300);
    move_to(&mut runtime, 350.0, 50.0, 400);
    assert_eq!(ratio_value(&runtime), 100.0);
    runtime.blur_node(divider).expect("blur the divider");
    assert_eq!(ratio_value(&runtime), 75.0);
    assert_eq!(*proposals.borrow(), [0.75, 1.0, 0.75]);

    runtime
        .click_node(label_id(&runtime, "Set external"))
        .expect("external write");
    assert_eq!(ratio_value(&runtime), 12.5);
    assert_eq!(
        *proposals.borrow(),
        [0.75, 1.0, 0.75],
        "external writes are not proposals"
    );
}

#[test]
fn a_controlled_split_stays_at_the_external_value_when_proposals_are_ignored() {
    let (mut runtime, proposals) = controlled(false);
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 300.0, 50.0, 100);
    move_to(&mut runtime, 320.0, 50.0, 150);
    release(&mut runtime, 320.0, 50.0, 200);
    assert_eq!(
        ratio_value(&runtime),
        50.0,
        "external value stays authoritative"
    );
    assert_eq!(*proposals.borrow(), [0.75, 0.8]);
}

#[test]
fn uia_range_writes_are_clamped_and_disabled_splits_reject_everything() {
    let (mut runtime, changes, ends) = plain(SplitOptions::default().min_ratio(0.2).max_ratio(0.8));
    let divider = label_id(&runtime, LABEL);
    runtime
        .set_value_node(divider, "70")
        .expect("uia range write");
    assert_eq!(ratio_value(&runtime), 70.0);
    runtime
        .set_value_node(divider, "140")
        .expect("clamped uia range write");
    assert_eq!(ratio_value(&runtime), 80.0);
    assert_eq!(*changes.borrow(), [0.7, 0.8]);
    assert_eq!(
        *ends.borrow(),
        [0.7, 0.8],
        "a UIA write is a discrete gesture"
    );

    let (mut disabled, changes, ends) = plain(SplitOptions::default().disabled(true));
    let divider = label_id(&disabled, LABEL);
    let root = parent_id(&disabled, divider);
    press(&mut disabled, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut disabled, 350.0, 50.0, 100);
    release(&mut disabled, 350.0, 50.0, 200);
    disabled
        .keydown_node(divider, Key::ArrowRight)
        .expect("key");
    let _ = disabled.set_value_node(divider, "70");
    assert_eq!(ratio_value(&disabled), 50.0);
    assert!(changes.borrow().is_empty());
    assert!(ends.borrow().is_empty());
    assert!(
        snapshot(&disabled)
            .find_label(LABEL)
            .expect("the divider")
            .disabled()
    );
}

#[test]
fn keyboard_adjusts_by_the_configured_step_and_ignores_pointer_moves_mid_gesture() {
    let (mut runtime, changes, ends) = plain(SplitOptions::default().step(0.125));
    let divider = label_id(&runtime, LABEL);
    let root = parent_id(&runtime, divider);

    runtime
        .keydown_node(divider, Key::ArrowRight)
        .expect("right");
    assert_eq!(ratio_value(&runtime), 62.5);
    runtime.keydown_node(divider, Key::ArrowLeft).expect("left");
    assert_eq!(ratio_value(&runtime), 50.0);

    press(&mut runtime, divider, root, ROOT, 200.0, 50.0, 0);
    move_to(&mut runtime, 300.0, 50.0, 100);
    runtime
        .keydown_node(divider, Key::ArrowRight)
        .expect("key mid gesture");
    assert_eq!(
        ratio_value(&runtime),
        75.0,
        "a pointer gesture has one authority"
    );
    release(&mut runtime, 300.0, 50.0, 200);

    assert_eq!(*changes.borrow(), [0.625, 0.5, 0.75]);
    assert_eq!(*ends.borrow(), [0.625, 0.5, 0.75]);
}
