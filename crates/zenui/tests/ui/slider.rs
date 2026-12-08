//! `Slider` 与 `RangeSlider` 的指针、键盘、受控、禁用与语义矩阵。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::{
    SnapshotAction, SnapshotElement, SnapshotNode, SnapshotOrientation, SnapshotState,
};
use zenui::style::Direction;
use zenui::style::vocabulary::Role;
use zenui::ui::{RangeSlider, Slider, SliderOptions, SliderOrientation};

const LABEL: &str = "Volume";
const RANGE_LABEL: &str = "Price";
const RANGE_LOWER: &str = "Price minimum";
const RANGE_UPPER: &str = "Price maximum";

const TRACK: Rect = Rect::new(0.0, 0.0, 200.0, 24.0);
const VERTICAL_TRACK: Rect = Rect::new(0.0, 0.0, 24.0, 200.0);

type NumberLog = Rc<RefCell<Vec<f64>>>;
type PairLog = Rc<RefCell<Vec<(f64, f64)>>>;

fn hit(track: NodeId, rect: Rect) -> HitPath {
    HitPath::new(vec![HitLevel::new(track, rect)])
}

fn pointer_input(
    runtime: &Runtime,
    kind: PointerEventKind,
    x: f32,
    y: f32,
    path: Option<HitPath>,
    time: u64,
) -> PointerInput {
    // 指针输入不再携带时间；派发前把 runtime 假时钟设到测试时间线。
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

fn send(
    runtime: &mut Runtime,
    kind: PointerEventKind,
    x: f32,
    y: f32,
    path: Option<HitPath>,
    time: u64,
) {
    let input = pointer_input(runtime, kind, x, y, path, time);
    runtime.dispatch_pointer(input).expect("pointer turn");
}

fn press(runtime: &mut Runtime, track: NodeId, x: f32, y: f32, time: u64) {
    press_in(runtime, track, TRACK, x, y, time);
}

fn press_in(runtime: &mut Runtime, track: NodeId, rect: Rect, x: f32, y: f32, time: u64) {
    send(
        runtime,
        PointerEventKind::Down,
        x,
        y,
        Some(hit(track, rect)),
        time,
    );
    // 与真实宿主一致：按下后派发 press intent，焦点落在最近的可聚焦祖先上。
    runtime
        .dispatch_intent(Intent::press(track, None))
        .expect("press turn");
}

fn move_to(runtime: &mut Runtime, x: f32, y: f32, time: u64) {
    send(runtime, PointerEventKind::Move, x, y, None, time);
}

fn release(runtime: &mut Runtime, x: f32, y: f32, time: u64) {
    send(runtime, PointerEventKind::Up, x, y, None, time);
}

fn repeat_key(runtime: &mut Runtime, node: NodeId, key: Key) {
    runtime
        .dispatch_intent(Intent::keydown_with(
            node,
            key,
            Code::Other(0),
            Modifiers::new(false, false, false, false),
            true,
        ))
        .expect("repeat keydown");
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
    let presenting = snapshot(runtime);
    presenting
        .find_label(label)
        .and_then(SnapshotElement::text_value)
        .unwrap_or_else(|| panic!("value of `{label}`"))
        .to_owned()
}

fn element<'a>(
    presenting: &'a zenui::presentation::PresentationSnapshot,
    label: &str,
) -> &'a SnapshotElement {
    presenting
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
}

fn single(value: f64, options: SliderOptions) -> (Runtime, NumberLog, NumberLog) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let ends = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let changes = Rc::clone(&changes);
        let ends = Rc::clone(&ends);
        runtime
            .mount(move || {
                Slider::builder()
                    .label(LABEL)
                    .value(value)
                    .min(0.0)
                    .max(100.0)
                    .step(1.0)
                    .on_change(move |next: f64, _| changes.borrow_mut().push(next))
                    .on_change_end(move |next: f64, _| ends.borrow_mut().push(next))
                    .options(options)
                    .mount()
            })
            .expect("mount slider");
    }
    (runtime, changes, ends)
}

fn range(lower: f64, upper: f64, step: f64, options: SliderOptions) -> (Runtime, PairLog, PairLog) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let ends = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let changes = Rc::clone(&changes);
        let ends = Rc::clone(&ends);
        runtime
            .mount(move || {
                RangeSlider::builder()
                    .label(RANGE_LABEL)
                    .value((lower, upper))
                    .min(0.0)
                    .max(100.0)
                    .step(step)
                    .on_change(move |lo: f64, hi: f64, _| changes.borrow_mut().push((lo, hi)))
                    .on_change_end(move |lo: f64, hi: f64, _| ends.borrow_mut().push((lo, hi)))
                    .options(options)
                    .mount()
            })
            .expect("mount range slider");
    }
    (runtime, changes, ends)
}

fn range_track(runtime: &Runtime) -> NodeId {
    let lower = label_id(runtime, RANGE_LOWER);
    parent_id(runtime, lower)
}

#[test]
fn a_single_slider_publishes_range_value_semantics() {
    let (runtime, _, _) = single(30.0, SliderOptions::default());
    let presenting = snapshot(&runtime);
    let slider = element(&presenting, LABEL);

    assert_eq!(slider.text_value(), Some("30"));
    assert_eq!(slider.semantics().role(), Some(Role::Slider));
    assert!(slider.semantics().has_action(SnapshotAction::Input));
    let value_range = slider.semantics().value_range().expect("range semantics");
    assert_eq!(
        (value_range.min(), value_range.max(), value_range.step()),
        (Some(0.0), Some(100.0), Some(1.0))
    );
    assert_eq!(
        slider.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_ne!(
        slider.semantics().state(SnapshotState::ReadOnly),
        Some(true)
    );
    assert!(!slider.disabled());
    assert_eq!(
        slider
            .semantics()
            .relations()
            .and_then(|relations| relations.described_by())
            .and_then(|target| presenting.node(target))
            .map(SnapshotElement::text),
        Some(String::from("30")),
        "the formatted value text supplies the description"
    );
}

#[test]
fn a_pointer_drag_snaps_clamps_and_ends_the_gesture_once() {
    let (mut runtime, changes, ends) = single(0.0, SliderOptions::default());
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 50.0, 10.0, 0);
    assert_eq!(*changes.borrow(), [25.0], "the press positions the value");
    assert!(ends.borrow().is_empty(), "down is not a gesture end");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from(LABEL)),
        "the press focuses the slider thumb"
    );

    // 捕获仍把窗口外的移动路由到轨道；目标矩形来自按下时的已提交几何。
    move_to(&mut runtime, 150.0, 10.0, 100);
    assert_eq!(*changes.borrow(), [25.0, 75.0]);
    move_to(&mut runtime, 300.0, 10.0, 200);
    assert_eq!(*changes.borrow(), [25.0, 75.0, 100.0], "clamped at max");

    release(&mut runtime, 300.0, 10.0, 300);
    assert_eq!(*ends.borrow(), [100.0], "one end per gesture");
    release(&mut runtime, 300.0, 10.0, 400);
    assert_eq!(*ends.borrow(), [100.0], "a stray release is not a new end");
}

#[test]
fn a_slider_click_does_not_activate_an_ancestor_click() {
    let clicks = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let clicks = Rc::clone(&clicks);
        runtime
            .mount(move || {
                let clicks = Rc::clone(&clicks);
                view! {
                    <view on:click={move |_| clicks.set(clicks.get() + 1)}>
                        <Slider
                            label={LABEL}
                            value={0.0}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            on_change={|_next: f64, _| {}}
                            on_change_end={|_next: f64, _| {}}
                            options={SliderOptions::default()}
                        />
                    </view>
                }
            })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 40.0, 10.0, 0);
    release(&mut runtime, 40.0, 10.0, 100);
    assert_eq!(
        clicks.get(),
        0,
        "the consumed pointer sequence suppresses click"
    );
    assert_eq!(value_of(&runtime, LABEL), "20");
}

#[test]
fn the_keyboard_matrix_moves_by_step_page_and_bounds() {
    let (mut runtime, changes, ends) = single(10.0, SliderOptions::default());
    let thumb = label_id(&runtime, LABEL);

    runtime.keydown_node(thumb, Key::ArrowRight).expect("right");
    assert_eq!(value_of(&runtime, LABEL), "11");
    repeat_key(&mut runtime, thumb, Key::ArrowRight);
    assert_eq!(value_of(&runtime, LABEL), "12", "repeat is one more step");

    runtime.keydown_node(thumb, Key::PageUp).expect("page up");
    assert_eq!(value_of(&runtime, LABEL), "22");
    runtime.keydown_node(thumb, Key::Home).expect("home");
    assert_eq!(value_of(&runtime, LABEL), "0");
    runtime.keydown_node(thumb, Key::End).expect("end");
    assert_eq!(value_of(&runtime, LABEL), "100");
    runtime.keydown_node(thumb, Key::ArrowLeft).expect("left");
    assert_eq!(value_of(&runtime, LABEL), "99");
    runtime
        .keydown_node(thumb, Key::ArrowRight)
        .expect("right again");
    assert_eq!(value_of(&runtime, LABEL), "100");

    assert_eq!(
        *changes.borrow(),
        [11.0, 12.0, 22.0, 0.0, 100.0, 99.0, 100.0]
    );
    assert_eq!(
        *ends.borrow(),
        [11.0, 12.0, 22.0, 0.0, 100.0, 99.0, 100.0],
        "each discrete key change is a complete gesture"
    );

    runtime.keydown_node(thumb, Key::End).expect("end");
    assert_eq!(
        changes.borrow().last().copied(),
        Some(100.0),
        "a no-op key is silent"
    );
}

#[test]
fn a_vertical_slider_reads_the_y_axis_and_reports_orientation() {
    let (mut runtime, changes, _) = single(
        0.0,
        SliderOptions::default().orientation(SliderOrientation::Vertical),
    );
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    assert_eq!(
        element(&snapshot(&runtime), LABEL)
            .semantics()
            .orientation(),
        Some(SnapshotOrientation::Vertical)
    );

    // 垂直轨道的最大值在顶部。
    press_in(&mut runtime, track, VERTICAL_TRACK, 10.0, 50.0, 0);
    assert_eq!(value_of(&runtime, LABEL), "75");
    move_to(&mut runtime, 10.0, 150.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "25");
    release(&mut runtime, 10.0, 150.0, 200);

    runtime.keydown_node(thumb, Key::ArrowUp).expect("up");
    assert_eq!(value_of(&runtime, LABEL), "26");
    runtime.keydown_node(thumb, Key::ArrowLeft).expect("left");
    assert_eq!(
        value_of(&runtime, LABEL),
        "26",
        "horizontal arrows do not change a vertical slider"
    );
    assert_eq!(*changes.borrow(), [75.0, 25.0, 26.0]);
}

#[test]
fn an_rtl_slider_reverses_pointer_and_horizontal_arrow_mapping() {
    let (mut runtime, _, _) = single(0.0, SliderOptions::default().direction(Direction::Rtl));
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 50.0, 10.0, 0);
    assert_eq!(
        value_of(&runtime, LABEL),
        "75",
        "the right edge is the minimum in RTL"
    );
    release(&mut runtime, 50.0, 10.0, 100);

    runtime.keydown_node(thumb, Key::ArrowRight).expect("right");
    assert_eq!(value_of(&runtime, LABEL), "74", "ArrowRight decreases");
    runtime.keydown_node(thumb, Key::ArrowLeft).expect("left");
    assert_eq!(value_of(&runtime, LABEL), "75", "ArrowLeft increases");
}

#[test]
fn a_disabled_slider_rejects_pointer_keyboard_and_uia_writes() {
    let (mut runtime, changes, ends) = single(30.0, SliderOptions::default().disabled(true));
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 60.0, 10.0, 0);
    release(&mut runtime, 60.0, 10.0, 100);
    runtime.keydown_node(thumb, Key::ArrowRight).expect("key");
    let _ = runtime.set_value_node(thumb, "80");

    assert_eq!(value_of(&runtime, LABEL), "30");
    assert!(changes.borrow().is_empty());
    assert!(ends.borrow().is_empty());
    assert_eq!(runtime.focused().and_then(|focus| focus.label), None);
    assert!(element(&snapshot(&runtime), LABEL).disabled());
}

#[component]
fn FreezableSlider(changes: NumberLog) -> MountResult<MountPlan> {
    let disabled = signal(false);
    view! {
        <view>
            <Slider
                label={LABEL}
                value={0.0}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={move |next: f64, _| changes.borrow_mut().push(next)}
                on_change_end={|_next: f64, _| {}}
                options={SliderOptions::default().disabled(disabled)}
            />
            <button aria:label="Freeze" on:click={move |_| disabled.set(true)}>"Freeze"</button>
            <button aria:label="Thaw" on:click={move |_| disabled.set(false)}>"Thaw"</button>
        </view>
    }
}

#[test]
fn disabling_mid_drag_cancels_the_gesture_and_the_slider_recovers() {
    let changes: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let changes = Rc::clone(&changes);
        runtime
            .mount(move || view! { <FreezableSlider changes={changes} /> })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    let freeze = label_id(&runtime, "Freeze");
    let thaw = label_id(&runtime, "Thaw");

    press(&mut runtime, track, 40.0, 10.0, 0);
    assert_eq!(value_of(&runtime, LABEL), "20");
    runtime.click_node(freeze).expect("freeze");
    move_to(&mut runtime, 150.0, 10.0, 100);
    assert_eq!(
        value_of(&runtime, LABEL),
        "20",
        "the disabled gate cancels the session without rolling the value back"
    );
    release(&mut runtime, 150.0, 10.0, 200);

    // 捕获目标没有被禁用，因此取消后行为不残留活动指针；重新启用后能开始
    // 新的手势。
    runtime.click_node(thaw).expect("thaw");
    press(&mut runtime, track, 80.0, 10.0, 300);
    assert_eq!(value_of(&runtime, LABEL), "40");
    release(&mut runtime, 80.0, 10.0, 400);
    assert_eq!(*changes.borrow(), [20.0, 40.0]);
}

#[test]
fn a_read_only_slider_stays_focusable_but_never_changes_value() {
    let (mut runtime, changes, ends) = single(30.0, SliderOptions::default().read_only(true));
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 60.0, 10.0, 0);
    release(&mut runtime, 60.0, 10.0, 100);
    runtime.keydown_node(thumb, Key::ArrowRight).expect("key");
    let _ = runtime.set_value_node(thumb, "80");

    assert_eq!(value_of(&runtime, LABEL), "30");
    assert!(changes.borrow().is_empty());
    assert!(ends.borrow().is_empty());
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from(LABEL)),
        "read-only keeps focus and announcement"
    );
    assert_eq!(
        element(&snapshot(&runtime), LABEL)
            .semantics()
            .state(SnapshotState::ReadOnly),
        Some(true)
    );
}

#[component]
fn ControlledSlider(proposals: NumberLog, converge: bool) -> MountResult<MountPlan> {
    let value = signal(20.0);
    view! {
        <view>
            <Slider
                label={LABEL}
                value={value}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={move |next: f64, _| {
                    proposals.borrow_mut().push(next);
                    if converge {
                        value.set(next);
                    }
                }}
                on_change_end={|_next: f64, _| {}}
                options={SliderOptions::default()}
            />
            <button aria:label="Set external" on:click={move |_| value.set(90.0)}>"Set"</button>
        </view>
    }
}

fn controlled(converge: bool) -> (Runtime, NumberLog) {
    let proposals: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let proposals = Rc::clone(&proposals);
        runtime
            .mount(move || {
                view! {
                    <ControlledSlider proposals={proposals} converge={converge} />
                }
            })
            .expect("mount");
    }
    (runtime, proposals)
}

#[test]
fn a_controlled_slider_converges_when_the_application_accepts_proposals() {
    let (mut runtime, proposals) = controlled(true);
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 60.0, 10.0, 0);
    release(&mut runtime, 60.0, 10.0, 100);

    assert_eq!(*proposals.borrow(), [30.0]);
    assert_eq!(value_of(&runtime, LABEL), "30");

    // 外部写入不需要交互就能改变已提交值与 UIA 读取。
    let set = label_id(&runtime, "Set external");
    runtime.click_node(set).expect("external write");
    assert_eq!(value_of(&runtime, LABEL), "90");
    assert_eq!(
        *proposals.borrow(),
        [30.0],
        "external writes are not proposals"
    );
}

#[test]
fn a_controlled_slider_converges_back_when_the_application_ignores_proposals() {
    let (mut runtime, proposals) = controlled(false);
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 60.0, 10.0, 0);
    move_to(&mut runtime, 80.0, 10.0, 100);
    release(&mut runtime, 80.0, 10.0, 200);

    assert_eq!(*proposals.borrow(), [30.0, 40.0]);
    assert_eq!(
        value_of(&runtime, LABEL),
        "20",
        "the external value stays authoritative"
    );
}

#[component]
fn RacingSlider(proposals: NumberLog) -> MountResult<MountPlan> {
    let value = signal(10.0);
    view! {
        <view>
            <Slider
                label={LABEL}
                value={value}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={move |next: f64, _| proposals.borrow_mut().push(next)}
                on_change_end={|_next: f64, _| {}}
                options={SliderOptions::default()}
            />
            <button aria:label="Jump" on:click={move |_| value.set(80.0)}>"Jump"</button>
        </view>
    }
}

#[test]
fn an_external_value_change_between_pointer_events_rebases_the_drag() {
    let proposals: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let proposals = Rc::clone(&proposals);
        runtime
            .mount(move || view! { <RacingSlider proposals={proposals} /> })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 20.0, 10.0, 0);
    assert_eq!(value_of(&runtime, LABEL), "10", "the proposal is rejected");

    runtime
        .click_node(label_id(&runtime, "Jump"))
        .expect("jump");
    assert_eq!(value_of(&runtime, LABEL), "80");

    // 下一次移动先同步外部值，再从指针位置映射；不会从旧的本地值跳变。
    move_to(&mut runtime, 30.0, 10.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "80");
    release(&mut runtime, 30.0, 10.0, 200);
}

#[test]
fn range_slider_thumbs_pick_nearest_and_cannot_cross() {
    let (mut runtime, changes, ends) = range(20.0, 80.0, 1.0, SliderOptions::default());
    let track = range_track(&runtime);

    assert_eq!(
        element(&snapshot(&runtime), RANGE_LOWER).text_value(),
        Some("20")
    );
    assert_eq!(
        element(&snapshot(&runtime), RANGE_UPPER).text_value(),
        Some("80")
    );

    // 指针靠近 upper（0.8）时选择 upper。
    press(&mut runtime, track, 160.0, 10.0, 0);
    assert_eq!(value_of(&runtime, RANGE_UPPER), "80");
    assert_eq!(value_of(&runtime, RANGE_LOWER), "20");
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from(RANGE_UPPER))
    );

    // 越过 lower 时停在它上面，不交换。
    move_to(&mut runtime, 20.0, 10.0, 100);
    assert_eq!(value_of(&runtime, RANGE_LOWER), "20");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "20");
    move_to(&mut runtime, 0.0, 10.0, 200);
    assert_eq!(value_of(&runtime, RANGE_UPPER), "20");
    release(&mut runtime, 0.0, 10.0, 300);

    // 端点相等时按指针位于两 thumb 的哪一侧选择。
    press(&mut runtime, track, 30.0, 10.0, 400);
    assert_eq!(value_of(&runtime, RANGE_LOWER), "15");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "20");
    release(&mut runtime, 30.0, 10.0, 500);

    assert!(changes.borrow().contains(&(20.0, 20.0)));
    assert_eq!(ends.borrow().len(), 2, "one end per pointer gesture");
}

#[test]
fn range_keyboard_edits_only_the_focused_thumb() {
    let (mut runtime, changes, _) = range(20.0, 80.0, 1.0, SliderOptions::default());
    let lower = label_id(&runtime, RANGE_LOWER);
    let upper = label_id(&runtime, RANGE_UPPER);

    runtime.focus_node(lower).expect("focus lower");
    runtime.keydown_node(lower, Key::ArrowRight).expect("right");
    assert_eq!(value_of(&runtime, RANGE_LOWER), "21");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "80");

    runtime.keydown_node(lower, Key::End).expect("end");
    assert_eq!(
        value_of(&runtime, RANGE_LOWER),
        "80",
        "lower stops at upper"
    );

    runtime.focus_node(upper).expect("focus upper");
    runtime.keydown_node(upper, Key::Home).expect("home");
    assert_eq!(
        value_of(&runtime, RANGE_UPPER),
        "80",
        "upper stops at lower"
    );

    runtime.keydown_node(upper, Key::End).expect("end");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "100");
    runtime.keydown_node(lower, Key::Home).expect("home");
    assert_eq!(value_of(&runtime, RANGE_LOWER), "0");
    assert_eq!(changes.borrow().last().copied(), Some((0.0, 100.0)));
}

#[test]
fn uia_range_writes_snap_clamp_and_never_cross_range_thumbs() {
    let (mut runtime, changes, ends) = single(30.0, SliderOptions::default());
    let thumb = label_id(&runtime, LABEL);
    let _ = runtime.set_value_node(thumb, "12.4").expect("uia write");
    assert_eq!(value_of(&runtime, LABEL), "12", "snapped to step");
    let _ = runtime.set_value_node(thumb, "140").expect("uia write");
    assert_eq!(value_of(&runtime, LABEL), "100", "clamped at max");
    assert_eq!(*changes.borrow(), [12.0, 100.0]);
    assert_eq!(*ends.borrow(), [12.0, 100.0]);

    let (mut runtime, changes, _) = range(20.0, 80.0, 1.0, SliderOptions::default());
    let lower = label_id(&runtime, RANGE_LOWER);
    let upper = label_id(&runtime, RANGE_UPPER);
    let _ = runtime.set_value_node(lower, "90").expect("write lower");
    assert_eq!(
        (
            value_of(&runtime, RANGE_LOWER),
            value_of(&runtime, RANGE_UPPER)
        ),
        (String::from("80"), String::from("80")),
        "a write past the sibling clamps instead of swapping"
    );
    let _ = runtime.set_value_node(upper, "10").expect("write upper");
    assert_eq!(
        (
            value_of(&runtime, RANGE_LOWER),
            value_of(&runtime, RANGE_UPPER)
        ),
        (String::from("80"), String::from("80"))
    );
    assert_eq!(*changes.borrow(), [(80.0, 80.0)]);
}

#[test]
fn the_custom_formatter_feeds_the_value_text_and_description() {
    let (runtime, _, _) = single(
        30.0,
        SliderOptions::default().format(|value| format!("{value:.0}%")),
    );
    assert_eq!(runtime.texts(), vec!["30%"]);
    let presenting = snapshot(&runtime);
    let slider = element(&presenting, LABEL);
    let described = slider
        .semantics()
        .relations()
        .and_then(|relations| relations.described_by())
        .expect("described-by");
    assert_eq!(
        presenting.node(described).map(SnapshotElement::text),
        Some(String::from("30%"))
    );
}

#[component]
fn FocusableSlider(ends: NumberLog) -> MountResult<MountPlan> {
    view! {
        <view>
            <Slider
                label={LABEL}
                value={0.0}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={|_next: f64, _| {}}
                on_change_end={move |next: f64, _| ends.borrow_mut().push(next)}
                options={SliderOptions::default()}
            />
            <button aria:label="Elsewhere">"Elsewhere"</button>
        </view>
    }
}

#[test]
fn losing_focus_mid_drag_cancels_without_a_gesture_end() {
    let ends: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let ends = Rc::clone(&ends);
        runtime
            .mount(move || view! { <FocusableSlider ends={ends} /> })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    let elsewhere = label_id(&runtime, "Elsewhere");

    press(&mut runtime, track, 50.0, 10.0, 0);
    runtime.focus_node(elsewhere).expect("focus elsewhere");
    move_to(&mut runtime, 150.0, 10.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "25", "the drag was cancelled");
    release(&mut runtime, 150.0, 10.0, 200);
    assert!(ends.borrow().is_empty(), "a cancelled gesture has no end");
}

#[test]
fn ticks_do_not_add_semantic_nodes() {
    let (runtime, _, _) = single(30.0, SliderOptions::default().ticks(5));
    let presenting = snapshot(&runtime);
    assert_eq!(
        presenting
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::Slider))
            .count(),
        1,
        "decorative ticks and fills are spacers"
    );
    assert!(
        presenting
            .elements()
            .filter(|element| element.semantics().role() == Some(Role::Spacer))
            .count()
            >= 10
    );
}

fn cancel(runtime: &mut Runtime, x: f32, y: f32, time: u64) {
    send(runtime, PointerEventKind::Cancel, x, y, None, time);
}

#[test]
fn a_pointer_cancel_ends_the_gesture_without_a_change_end() {
    let (mut runtime, changes, ends) = single(0.0, SliderOptions::default());
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 50.0, 10.0, 0);
    move_to(&mut runtime, 100.0, 10.0, 100);
    cancel(&mut runtime, 100.0, 10.0, 200);
    assert_eq!(
        value_of(&runtime, LABEL),
        "50",
        "cancel keeps the mapped value"
    );
    move_to(&mut runtime, 150.0, 10.0, 300);
    release(&mut runtime, 150.0, 10.0, 400);
    assert_eq!(*changes.borrow(), [25.0, 50.0]);
    assert!(ends.borrow().is_empty(), "a cancelled gesture has no end");
}

#[test]
fn keyboard_adjustment_is_ignored_while_a_pointer_gesture_is_active() {
    let (mut runtime, changes, ends) = single(0.0, SliderOptions::default());
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 50.0, 10.0, 0);
    runtime.keydown_node(thumb, Key::ArrowRight).expect("key");
    assert_eq!(value_of(&runtime, LABEL), "25", "the drag owns the value");
    release(&mut runtime, 50.0, 10.0, 100);
    assert_eq!(*changes.borrow(), [25.0]);
    assert_eq!(*ends.borrow(), [25.0], "one gesture still has one end");
}

#[test]
fn a_gesture_without_a_value_change_has_no_change_or_end() {
    let (mut runtime, changes, ends) = single(50.0, SliderOptions::default());
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 100.0, 10.0, 0);
    release(&mut runtime, 100.0, 10.0, 100);
    assert!(changes.borrow().is_empty());
    assert!(ends.borrow().is_empty());
}

#[component]
fn ComputedSlider() -> MountResult<MountPlan> {
    let source = signal(20.0);
    let value = memo(move || source.get());
    view! {
        <view>
            <Slider
                label={LABEL}
                value={value}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={|_next: f64, _| {}}
                on_change_end={|_next: f64, _| {}}
                options={SliderOptions::default()}
            />
            <button aria:label="Advance" on:click={move |_| source.set(70.0)}>"Advance"</button>
        </view>
    }
}

#[test]
fn a_computed_controlled_value_follows_its_dependencies() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <ComputedSlider /> })
        .expect("mount");
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    assert_eq!(value_of(&runtime, LABEL), "20");
    runtime
        .click_node(label_id(&runtime, "Advance"))
        .expect("advance");
    assert_eq!(value_of(&runtime, LABEL), "70");

    // 计算值只读；交互提案被忽略后收敛回依赖值。
    press(&mut runtime, track, 100.0, 10.0, 0);
    release(&mut runtime, 100.0, 10.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "70");
}

#[component]
fn ControlledRange(converge: bool, proposals: PairLog) -> MountResult<MountPlan> {
    let value = signal((20.0, 80.0));
    view! {
        <view>
            <RangeSlider
                label={RANGE_LABEL}
                value={value}
                min={0.0}
                max={100.0}
                step={1.0}
                on_change={move |lower: f64, upper: f64, _| {
                    proposals.borrow_mut().push((lower, upper));
                    if converge {
                        value.set((lower, upper));
                    }
                }}
                on_change_end={|_lower: f64, _upper: f64, _| {}}
                options={SliderOptions::default()}
            />
        </view>
    }
}

#[test]
fn a_controlled_range_slider_accepts_pair_proposals() {
    let proposals: PairLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let proposals = Rc::clone(&proposals);
        runtime
            .mount(move || view! { <ControlledRange converge=true proposals={proposals} /> })
            .expect("mount");
    }
    let track = range_track(&runtime);

    press(&mut runtime, track, 120.0, 10.0, 0);
    release(&mut runtime, 120.0, 10.0, 100);
    assert_eq!(
        *proposals.borrow(),
        [(20.0, 60.0)],
        "the upper thumb is moved alone"
    );
    assert_eq!(value_of(&runtime, RANGE_LOWER), "20");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "60");
}

#[test]
fn slider_change_details_commit_details_and_cancel() {
    use zenui::ui::behavior::kernel::{ChangeDetails, ChangeReason, ChangeSource, CommitDetails};

    type ChangeLog = Rc<RefCell<Vec<(f64, ChangeReason, ChangeSource)>>>;
    type CommitLog = Rc<RefCell<Vec<(f64, ChangeReason, ChangeSource)>>>;

    let changes: ChangeLog = Rc::new(RefCell::new(Vec::new()));
    let commits: CommitLog = Rc::new(RefCell::new(Vec::new()));
    let cancel_next = Rc::new(Cell::new(false));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let changes = Rc::clone(&changes);
            let commits = Rc::clone(&commits);
            let cancel_next = Rc::clone(&cancel_next);
            move || {
                view! {
                    <Slider
                        label={LABEL}
                        value={50.0}
                        min={0.0}
                        max={100.0}
                        step={5.0}
                        on_change={move |value: f64, details: ChangeDetails| {
                            changes.borrow_mut().push((
                                value,
                                details.reason(),
                                details.source(),
                            ));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        }}
                        on_change_end={move |value: f64, details: CommitDetails| {
                            commits.borrow_mut().push((
                                value,
                                details.reason(),
                                details.source(),
                            ));
                        }}
                        options={SliderOptions::default()}
                    />
                }
            }
        })
        .expect("mount slider");

    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    // 1. 触控按下 + 拖动 + 释放：TrackPress / Drag + CommitDetails(Drag, Touch)。
    let send_touch =
        |rt: &mut Runtime, kind: PointerEventKind, x: f32, path: Option<HitPath>, t: u64| {
            if let Some(clock) = rt.fake_clock() {
                clock.set(Duration::from_millis(t));
            }
            let mut input = PointerInput::new(kind, 1, PointerType::Touch, Point::new(x, 12.0))
                .with_hit_path(path);
            if matches!(kind, PointerEventKind::Down | PointerEventKind::Up) {
                input = input.with_button(Some(MouseButton::Primary)).with_buttons(
                    if kind == PointerEventKind::Down {
                        PointerButtons::new(true, false, false)
                    } else {
                        PointerButtons::NONE
                    },
                );
            }
            rt.dispatch_pointer(input).expect("touch turn");
        };
    send_touch(
        &mut runtime,
        PointerEventKind::Down,
        120.0,
        Some(hit(track, TRACK)),
        0,
    );
    send_touch(&mut runtime, PointerEventKind::Move, 140.0, None, 40);
    send_touch(&mut runtime, PointerEventKind::Up, 140.0, None, 80);

    // 2. 键盘方向键：StepKey + Keyboard。
    runtime.focus_node(thumb).expect("focus thumb");
    runtime
        .keydown_node(thumb, Key::ArrowRight)
        .expect("step right");

    // 3. UIA input：AccessibilityAdjust + Virtual。
    runtime.input(LABEL, "80").expect("uia adjust");

    // 4. 非受控 cancel() 保留值并且不触发 on_change_end。
    cancel_next.set(true);
    runtime
        .keydown_node(thumb, Key::ArrowRight)
        .expect("canceled step");
    assert_eq!(value_of(&runtime, LABEL), "80");

    assert_eq!(
        *changes.borrow(),
        vec![
            (60.0, ChangeReason::TrackPress, ChangeSource::Touch),
            (70.0, ChangeReason::Drag, ChangeSource::Touch),
            (75.0, ChangeReason::StepKey, ChangeSource::Keyboard),
            (
                80.0,
                ChangeReason::AccessibilityAdjust,
                ChangeSource::Virtual
            ),
            (85.0, ChangeReason::StepKey, ChangeSource::Keyboard),
        ]
    );
    assert_eq!(
        *commits.borrow(),
        vec![
            (70.0, ChangeReason::Drag, ChangeSource::Touch),
            (75.0, ChangeReason::StepKey, ChangeSource::Keyboard),
            (
                80.0,
                ChangeReason::AccessibilityAdjust,
                ChangeSource::Virtual
            ),
        ]
    );
}
