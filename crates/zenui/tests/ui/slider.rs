//! 统一滑块原语（单值、双端范围、三 thumb）与 `zenui::shadcn::Slider` 的
//! 指针、键盘、最小间距、受控、取消、控制器、禁用与语义矩阵。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::{
    SnapshotAction, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotOrientation, SnapshotState,
};
use zenui::shadcn::Slider as ShadcnSlider;
use zenui::style::Direction;
use zenui::style::vocabulary::Role;
use zenui::ui::behavior::kernel::{ChangeReason, ChangeSource};
use zenui::ui::{
    Slider, SliderChange, SliderChangeDetails, SliderCommit, SliderCommitDetails, SliderContext,
    SliderControl, SliderController, SliderFormat, SliderIndicator, SliderOrientation, SliderThumb,
    SliderThumbAlignment, SliderTrack, SliderValue,
};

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
    // 与真实宿主一致：按下后派发 press intent，验证控制区焦点代理不会误取消拖拽。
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

fn cancel(runtime: &mut Runtime, x: f32, y: f32, time: u64) {
    send(runtime, PointerEventKind::Cancel, x, y, None, time);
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

#[derive(Clone, Default)]
struct SingleCfg {
    orientation: SliderOrientation,
    direction: Direction,
    disabled: bool,
    read_only: bool,
    format: Option<SliderFormat>,
}

fn single(value: f64, cfg: SingleCfg) -> (Runtime, NumberLog, NumberLog) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let ends = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let changes = Rc::clone(&changes);
        let ends = Rc::clone(&ends);
        runtime
            .mount(move || {
                let mut builder = SliderContext::builder(value)
                    .min(0.0)
                    .max(100.0)
                    .step(1.0)
                    .orientation(cfg.orientation)
                    .direction(cfg.direction)
                    .disabled(cfg.disabled)
                    .read_only(cfg.read_only)
                    .on_value_change(SliderChange::single(move |next, _| {
                        changes.borrow_mut().push(next);
                    }))
                    .on_value_commit(SliderCommit::single(move |next, _| {
                        ends.borrow_mut().push(next);
                    }));
                if let Some(fmt) = cfg.format.clone() {
                    builder = builder.format(fmt);
                }
                let ctx = builder.build();
                view! {
                    <Slider context={ctx}>
                        <SliderControl context={ctx}>
                            <SliderTrack context={ctx}>
                                <SliderIndicator context={ctx} />
                            </SliderTrack>
                            <SliderThumb context={ctx} index={0usize} aria:label={LABEL} />
                        </SliderControl>
                        <SliderValue context={ctx} />
                    </Slider>
                }
            })
            .expect("mount slider");
    }
    (runtime, changes, ends)
}

fn range(lower: f64, upper: f64, step: f64, min_gap: u32) -> (Runtime, PairLog, PairLog) {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let ends = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let changes = Rc::clone(&changes);
        let ends = Rc::clone(&ends);
        runtime
            .mount(move || {
                let ctx = SliderContext::builder((lower, upper))
                    .min(0.0)
                    .max(100.0)
                    .step(step)
                    .min_steps_between_thumbs(min_gap)
                    .on_value_change(SliderChange::range(move |lo, hi, _| {
                        changes.borrow_mut().push((lo, hi));
                    }))
                    .on_value_commit(SliderCommit::range(move |lo, hi, _| {
                        ends.borrow_mut().push((lo, hi));
                    }))
                    .build();
                view! {
                    <Slider context={ctx} aria:label={RANGE_LABEL}>
                        <SliderControl context={ctx}>
                            <SliderTrack context={ctx}>
                                <SliderIndicator context={ctx} />
                            </SliderTrack>
                            <SliderThumb context={ctx} index={0usize} aria:label={RANGE_LOWER} />
                            <SliderThumb context={ctx} index={1usize} aria:label={RANGE_UPPER} />
                        </SliderControl>
                    </Slider>
                }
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
fn a_single_slider_publishes_range_value_semantics_and_formatted_value_text() {
    let (runtime, _, _) = single(
        30.0,
        SingleCfg {
            format: Some(SliderFormat::new(|v| format!("{v:.0}%"))),
            ..SingleCfg::default()
        },
    );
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
    assert_eq!(slider.semantics().value_text(), Some("30%"));
    assert_eq!(
        slider.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_ne!(
        slider.semantics().state(SnapshotState::ReadOnly),
        Some(true)
    );
    assert!(!slider.disabled());
    assert_eq!(runtime.texts(), vec!["30%"]);
}

#[test]
fn a_pointer_drag_snaps_clamps_and_commits_once() {
    let (mut runtime, changes, ends) = single(0.0, SingleCfg::default());
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);

    press(&mut runtime, track, 50.0, 10.0, 0);
    assert_eq!(*changes.borrow(), [25.0]);
    assert!(ends.borrow().is_empty());
    assert_eq!(
        runtime.focused().and_then(|focus| focus.label),
        Some(String::from(LABEL))
    );

    move_to(&mut runtime, 150.0, 10.0, 100);
    assert_eq!(*changes.borrow(), [25.0, 75.0]);
    move_to(&mut runtime, 300.0, 10.0, 200);
    assert_eq!(*changes.borrow(), [25.0, 75.0, 100.0]);

    release(&mut runtime, 300.0, 10.0, 300);
    assert_eq!(*ends.borrow(), [100.0]);
    release(&mut runtime, 300.0, 10.0, 400);
    assert_eq!(*ends.borrow(), [100.0]);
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
                        <ShadcnSlider
                            value={0.0}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            thumb_labels={vec![String::from(LABEL)]}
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
    assert_eq!(clicks.get(), 0);
    assert_eq!(value_of(&runtime, LABEL), "20");
}

#[test]
fn the_keyboard_matrix_moves_by_step_page_and_bounds() {
    let (mut runtime, changes, ends) = single(10.0, SingleCfg::default());
    let thumb = label_id(&runtime, LABEL);

    runtime.keydown_node(thumb, Key::ArrowRight).expect("right");
    assert_eq!(value_of(&runtime, LABEL), "11");
    repeat_key(&mut runtime, thumb, Key::ArrowRight);
    assert_eq!(value_of(&runtime, LABEL), "12");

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
    assert_eq!(*ends.borrow(), [11.0, 12.0, 22.0, 0.0, 100.0, 99.0, 100.0]);

    runtime.keydown_node(thumb, Key::End).expect("no-op end");
    assert_eq!(changes.borrow().len(), 7);
}

#[test]
fn vertical_and_rtl_sliders_map_axes_and_directions_accurately() {
    let (mut runtime, changes, _) = single(
        0.0,
        SingleCfg {
            orientation: SliderOrientation::Vertical,
            ..SingleCfg::default()
        },
    );
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    assert_eq!(
        element(&snapshot(&runtime), LABEL)
            .semantics()
            .orientation(),
        Some(SnapshotOrientation::Vertical)
    );

    press_in(&mut runtime, track, VERTICAL_TRACK, 10.0, 50.0, 0);
    assert_eq!(value_of(&runtime, LABEL), "75");
    move_to(&mut runtime, 10.0, 150.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "25");
    release(&mut runtime, 10.0, 150.0, 200);
    runtime.keydown_node(thumb, Key::ArrowUp).expect("up");
    assert_eq!(value_of(&runtime, LABEL), "26");
    runtime
        .keydown_node(thumb, Key::ArrowLeft)
        .expect("ignored");
    assert_eq!(value_of(&runtime, LABEL), "26");
    assert_eq!(*changes.borrow(), [75.0, 25.0, 26.0]);

    let (mut runtime, _, _) = single(
        0.0,
        SingleCfg {
            direction: Direction::Rtl,
            ..SingleCfg::default()
        },
    );
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    press(&mut runtime, track, 50.0, 10.0, 0);
    assert_eq!(value_of(&runtime, LABEL), "75");
    release(&mut runtime, 50.0, 10.0, 100);
    runtime.keydown_node(thumb, Key::ArrowRight).expect("right");
    assert_eq!(value_of(&runtime, LABEL), "74");
    runtime.keydown_node(thumb, Key::ArrowLeft).expect("left");
    assert_eq!(value_of(&runtime, LABEL), "75");
}

#[test]
fn disabled_read_only_and_mid_drag_disable_behave_honestly() {
    // 1. Disabled rejects everything.
    let (mut runtime, changes, ends) = single(
        30.0,
        SingleCfg {
            disabled: true,
            ..SingleCfg::default()
        },
    );
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    press(&mut runtime, track, 60.0, 10.0, 0);
    release(&mut runtime, 60.0, 10.0, 100);
    let _ = runtime.keydown_node(thumb, Key::ArrowRight);
    let _ = runtime.set_value_node(thumb, "80");
    assert_eq!(value_of(&runtime, LABEL), "30");
    assert!(changes.borrow().is_empty());
    assert!(ends.borrow().is_empty());
    assert_eq!(runtime.focused().and_then(|f| f.label), None);
    assert!(element(&snapshot(&runtime), LABEL).disabled());

    // 2. Read-only keeps focus without changing value.
    let (mut runtime, changes, ends) = single(
        30.0,
        SingleCfg {
            read_only: true,
            ..SingleCfg::default()
        },
    );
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
        runtime.focused().and_then(|f| f.label),
        Some(String::from(LABEL))
    );
    assert_eq!(
        element(&snapshot(&runtime), LABEL)
            .semantics()
            .state(SnapshotState::ReadOnly),
        Some(true)
    );

    // 3. Disabling mid-drag cancels cleanly and recovers on thaw.
    let changes: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let changes = Rc::clone(&changes);
        runtime
            .mount(move || {
                let disabled = signal(false);
                view! {
                    <view>
                        <ShadcnSlider
                            value={0.0}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            disabled={disabled}
                            thumb_labels={vec![String::from(LABEL)]}
                            on_value_change={SliderChange::single(move |next, _| {
                                changes.borrow_mut().push(next);
                            })}
                        />
                        <button aria:label="Freeze" on:click={move |_| disabled.set(true)}>"Freeze"</button>
                        <button aria:label="Thaw" on:click={move |_| disabled.set(false)}>"Thaw"</button>
                    </view>
                }
            })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    press(&mut runtime, track, 40.0, 10.0, 0);
    assert_eq!(value_of(&runtime, LABEL), "20");
    runtime.click_label("Freeze").expect("freeze");
    move_to(&mut runtime, 150.0, 10.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "20");
    release(&mut runtime, 150.0, 10.0, 200);
    runtime.click_label("Thaw").expect("thaw");
    press(&mut runtime, track, 80.0, 10.0, 300);
    assert_eq!(value_of(&runtime, LABEL), "40");
    release(&mut runtime, 80.0, 10.0, 400);
    assert_eq!(*changes.borrow(), [20.0, 40.0]);
}

#[test]
fn controlled_slider_converges_and_rebases_on_external_writes() {
    let proposals: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let proposals = Rc::clone(&proposals);
        runtime
            .mount(move || {
                let val = signal(20.0);
                view! {
                    <view>
                        <ShadcnSlider
                            value={val}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            thumb_labels={vec![String::from(LABEL)]}
                            on_value_change={SliderChange::single(move |next, _| {
                                proposals.borrow_mut().push(next);
                                val.set(next);
                            })}
                        />
                        <button aria:label="Set external" on:click={move |_| val.set(90.0)}>"Set"</button>
                    </view>
                }
            })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    press(&mut runtime, track, 60.0, 10.0, 0);
    release(&mut runtime, 60.0, 10.0, 100);
    assert_eq!(*proposals.borrow(), [30.0]);
    assert_eq!(value_of(&runtime, LABEL), "30");
    runtime.click_label("Set external").expect("external write");
    assert_eq!(value_of(&runtime, LABEL), "90");
    assert_eq!(*proposals.borrow(), [30.0]);
}

#[test]
fn range_and_three_thumb_sliders_enforce_bounds_min_gap_and_stacked_disambiguation() {
    // 1. 经典双端范围（min_gap = 0）：不可交叉，重合点按拖动方向仲裁。
    let (mut runtime, changes, ends) = range(20.0, 80.0, 1.0, 0);
    let track = range_track(&runtime);
    press(&mut runtime, track, 160.0, 10.0, 0);
    move_to(&mut runtime, 20.0, 10.0, 100);
    assert_eq!(value_of(&runtime, RANGE_LOWER), "20");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "20");
    release(&mut runtime, 20.0, 10.0, 200);

    // 在两 thumb 重合的 20% 处按下，向右拖动应拉开 upper（不移动 lower）！
    press(&mut runtime, track, 40.0, 10.0, 300);
    move_to(&mut runtime, 100.0, 10.0, 350);
    assert_eq!(value_of(&runtime, RANGE_LOWER), "20");
    assert_eq!(value_of(&runtime, RANGE_UPPER), "50");
    release(&mut runtime, 100.0, 10.0, 400);
    assert!(changes.borrow().contains(&(20.0, 20.0)));
    assert_eq!(ends.borrow().len(), 2);

    // 2. 最小间距约束（min_steps_between_thumbs = 2, step = 5 => min gap = 10）。
    let (mut runtime, _, _) = range(20.0, 50.0, 5.0, 2);
    let lower = label_id(&runtime, RANGE_LOWER);
    let upper = label_id(&runtime, RANGE_UPPER);
    runtime.focus_node(lower).expect("focus lower");
    runtime.keydown_node(lower, Key::End).expect("lower end");
    assert_eq!(
        value_of(&runtime, RANGE_LOWER),
        "40",
        "lower thumb must respect min_steps_between_thumbs (50 - 2*5 = 40)"
    );
    let _ = runtime.set_value_node(upper, "30");
    assert_eq!(
        value_of(&runtime, RANGE_UPPER),
        "50",
        "UIA write respects sibling + min_gap"
    );

    // 3. 3-thumb 多滑块 + SliderController + SliderThumbAlignment::Edge。
    let ctrl = SliderController::new();
    let observed_vals: Rc<RefCell<Vec<Option<Vec<f64>>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let ctrl = ctrl.clone();
            let observed_vals = Rc::clone(&observed_vals);
            move || {
                let ctrl_read = ctrl.clone();
                let ctrl_set = ctrl.clone();
                let obs_read = Rc::clone(&observed_vals);
                let obs_set = Rc::clone(&observed_vals);
                view! {
                    <view>
                        <ShadcnSlider
                            value={vec![10.0, 50.0, 90.0]}
                            min={0.0}
                            max={100.0}
                            step={5.0}
                            min_steps_between_thumbs={2u32}
                            thumb_alignment={SliderThumbAlignment::Edge}
                            thumb_labels={vec![
                                String::from("Low"),
                                String::from("Mid"),
                                String::from("High"),
                            ]}
                            controller={ctrl}
                        />
                        <button
                            aria:label="ReadSliderCtrl"
                            on:click={move |_| obs_read.borrow_mut().push(ctrl_read.values())}
                        >"Read"</button>
                        <button
                            aria:label="SetSliderCtrl"
                            on:click={move |_| {
                                assert!(ctrl_set.set_values(&[15.0, 55.0, 85.0]));
                                obs_set.borrow_mut().push(ctrl_set.values());
                            }}
                        >"Set"</button>
                    </view>
                }
            }
        })
        .expect("mount 3-thumb");

    assert!(ctrl.is_attached());
    runtime
        .click_label("ReadSliderCtrl")
        .expect("read slider ctrl");
    assert_eq!(
        observed_vals.borrow().last().cloned(),
        Some(Some(vec![10.0, 50.0, 90.0]))
    );
    let mid = label_id(&runtime, "Mid");
    let snap = snapshot(&runtime);
    let mid_el = element(&snap, "Mid");
    let mid_range = mid_el.semantics().value_range().expect("mid range");
    assert_eq!(
        (mid_range.min(), mid_range.max()),
        (Some(20.0), Some(80.0)),
        "middle thumb UIA bounds stay clamped between Low+10 and High-10"
    );
    assert_eq!(
        mid_el.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("slider-thumb")
    );
    runtime.focus_node(mid).expect("focus mid");
    runtime.keydown_node(mid, Key::Home).expect("mid home");
    assert_eq!(value_of(&runtime, "Mid"), "20");
    runtime
        .click_label("SetSliderCtrl")
        .expect("set slider ctrl");
    assert_eq!(
        observed_vals.borrow().last().cloned(),
        Some(Some(vec![15.0, 55.0, 85.0]))
    );
    assert_eq!(value_of(&runtime, "Low"), "15");
    assert_eq!(value_of(&runtime, "Mid"), "55");
    assert_eq!(value_of(&runtime, "High"), "85");
}

#[test]
fn blur_cancel_and_details_sources_work_end_to_end() {
    // 1. 拖拽中途失焦取消手势且不触发 on_value_commit。
    let ends: NumberLog = Rc::new(RefCell::new(Vec::new()));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    {
        let ends = Rc::clone(&ends);
        runtime
            .mount(move || {
                view! {
                    <view>
                        <ShadcnSlider
                            value={0.0}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            thumb_labels={vec![String::from(LABEL)]}
                            on_value_commit={SliderCommit::single(move |next, _| {
                                ends.borrow_mut().push(next);
                            })}
                        />
                        <button aria:label="Elsewhere">"Elsewhere"</button>
                    </view>
                }
            })
            .expect("mount");
    }
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    let elsewhere = label_id(&runtime, "Elsewhere");
    press(&mut runtime, track, 50.0, 10.0, 0);
    runtime.focus_node(elsewhere).expect("focus elsewhere");
    move_to(&mut runtime, 150.0, 10.0, 100);
    assert_eq!(value_of(&runtime, LABEL), "25");
    release(&mut runtime, 150.0, 10.0, 200);
    assert!(ends.borrow().is_empty());

    // 2. Pointer cancel 与拖拽期间键盘屏蔽。
    let (mut runtime, changes, ends) = single(0.0, SingleCfg::default());
    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
    press(&mut runtime, track, 50.0, 10.0, 0);
    runtime
        .keydown_node(thumb, Key::ArrowRight)
        .expect("ignored");
    assert_eq!(value_of(&runtime, LABEL), "25");
    cancel(&mut runtime, 50.0, 10.0, 100);
    move_to(&mut runtime, 150.0, 10.0, 200);
    assert_eq!(*changes.borrow(), [25.0]);
    assert!(ends.borrow().is_empty());

    // 3. Touch TrackPress/Drag + Keyboard StepKey + Virtual AccessibilityAdjust + cancel().
    type ChangeLog = Rc<RefCell<Vec<(f64, ChangeReason, ChangeSource, Option<usize>)>>>;
    type CommitLog = Rc<RefCell<Vec<(f64, ChangeReason, ChangeSource, Option<usize>)>>>;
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
                    <ShadcnSlider
                        value={50.0}
                        min={0.0}
                        max={100.0}
                        step={5.0}
                        thumb_labels={vec![String::from(LABEL)]}
                        on_value_change={SliderChange::single(move |value: f64, details: SliderChangeDetails| {
                            changes.borrow_mut().push((
                                value,
                                details.reason(),
                                details.source(),
                                details.thumb(),
                            ));
                            if cancel_next.get() {
                                details.cancel();
                            }
                        })}
                        on_value_commit={SliderCommit::single(move |value: f64, details: SliderCommitDetails| {
                            commits.borrow_mut().push((
                                value,
                                details.reason(),
                                details.source(),
                                details.thumb(),
                            ));
                        })}
                    />
                }
            }
        })
        .expect("mount");

    let thumb = label_id(&runtime, LABEL);
    let track = parent_id(&runtime, thumb);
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

    runtime.focus_node(thumb).expect("focus thumb");
    runtime.keydown_node(thumb, Key::ArrowRight).expect("step");
    runtime.input(LABEL, "80").expect("uia adjust");
    cancel_next.set(true);
    runtime
        .keydown_node(thumb, Key::ArrowRight)
        .expect("canceled");
    assert_eq!(value_of(&runtime, LABEL), "80");

    assert_eq!(
        *changes.borrow(),
        vec![
            (60.0, ChangeReason::TrackPress, ChangeSource::Touch, Some(0)),
            (70.0, ChangeReason::Drag, ChangeSource::Touch, Some(0)),
            (75.0, ChangeReason::StepKey, ChangeSource::Keyboard, Some(0)),
            (
                80.0,
                ChangeReason::AccessibilityAdjust,
                ChangeSource::Virtual,
                Some(0)
            ),
            (85.0, ChangeReason::StepKey, ChangeSource::Keyboard, Some(0)),
        ]
    );
    assert_eq!(
        *commits.borrow(),
        vec![
            (70.0, ChangeReason::Drag, ChangeSource::Touch, Some(0)),
            (75.0, ChangeReason::StepKey, ChangeSource::Keyboard, Some(0)),
            (
                80.0,
                ChangeReason::AccessibilityAdjust,
                ChangeSource::Virtual,
                Some(0)
            ),
        ]
    );
}

#[test]
fn slider_r1_regressions_capture_loss_blur_mid_drag_gate_invalid_range_and_dynamic_thumbs() {
    // 1. 非法范围与不可行 min_steps_between_thumbs 在 build() 不 panic，挂载期返回 MountError。
    let mut bad_rt = Runtime::with_clock(FakeClock::new());
    let bad_err = bad_rt
        .mount(|| {
            let ctx = SliderContext::builder(5.0).min(10.0).max(0.0).build();
            view! { <Slider context={ctx} /> }
        })
        .expect_err("inverted range must return MountError instead of panicking");
    assert!(matches!(bad_err, MountError::Component("Slider")));

    let mut tight_rt = Runtime::with_clock(FakeClock::new());
    let tight_err = tight_rt
        .mount(|| {
            let ctx = SliderContext::builder((0.0, 10.0))
                .min(0.0)
                .max(10.0)
                .step(10.0)
                .min_steps_between_thumbs(2)
                .build();
            view! { <Slider context={ctx} /> }
        })
        .expect_err("infeasible min_steps_between_thumbs must return MountError");
    assert!(matches!(tight_err, MountError::Component("Slider")));

    // 2. 十进制网格 0.0..=0.3 step 0.1 可经 End 到达 0.3 且 UIA value-max="0.3"。
    let mut dec_rt = Runtime::with_clock(FakeClock::new());
    dec_rt
        .mount(|| {
            view! {
                <ShadcnSlider
                    value={0.0}
                    min={0.0}
                    max={0.3}
                    step={0.1}
                    thumb_labels={vec![String::from("DecSlider")]}
                />
            }
        })
        .expect("mount decimal slider");
    let dec_snap = snapshot(&dec_rt);
    let dec_el = element(&dec_snap, "DecSlider");
    assert_eq!(
        dec_el.semantics().value_range().and_then(|r| r.max()),
        Some(0.3)
    );
    let dec_id = dec_el.id();
    dec_rt.keydown_node(dec_id, Key::End).expect("end key");
    assert_eq!(value_of(&dec_rt, "DecSlider"), "0.3");

    // 3. LostPointerCapture 取消拖拽，之后再次按下拖拽正常恢复。
    let (mut cap_rt, cap_changes, cap_ends) = single(0.0, SingleCfg::default());
    let cap_thumb = label_id(&cap_rt, LABEL);
    let cap_track = parent_id(&cap_rt, cap_thumb);
    press(&mut cap_rt, cap_track, 50.0, 10.0, 0);
    assert_eq!(value_of(&cap_rt, LABEL), "25");
    cap_rt
        .dispatch_pointer(PointerInput::new(
            PointerEventKind::LostCapture,
            1,
            PointerType::Mouse,
            Point::new(50.0, 10.0),
        ))
        .expect("lost pointer capture");
    assert!(cap_ends.borrow().is_empty(), "lost capture must not commit");
    // 失捕后再次拖拽必须能启动新会话并正常提交。
    press(&mut cap_rt, cap_track, 100.0, 10.0, 100);
    move_to(&mut cap_rt, 160.0, 10.0, 150);
    release(&mut cap_rt, 160.0, 10.0, 200);
    assert_eq!(value_of(&cap_rt, LABEL), "80");
    assert_eq!(*cap_ends.borrow(), vec![80.0]);
    assert!(cap_changes.borrow().last() == Some(&80.0));

    // 4. 已聚焦 thumb 再次按下后移焦到外部按钮必须取消拖拽；移焦到从未聚焦的兄弟 thumb 则保留拖拽。
    let blur_ends: Rc<RefCell<Vec<Vec<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut blur_rt = Runtime::with_clock(FakeClock::new());
    blur_rt
        .mount({
            let blur_ends = Rc::clone(&blur_ends);
            move || {
                view! {
                    <view>
                        <button aria:label="OutsideBtn">"Outside"</button>
                        <ShadcnSlider
                            value={(20.0, 80.0)}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            thumb_labels={vec![String::from("LoThumb"), String::from("HiThumb")]}
                            on_value_commit={move |vals: &[f64], _| {
                                blur_ends.borrow_mut().push(vals.to_vec());
                            }}
                        />
                    </view>
                }
            }
        })
        .expect("mount blur slider");
    let lo_id = label_id(&blur_rt, "LoThumb");
    let hi_id = label_id(&blur_rt, "HiThumb");
    let out_id = label_id(&blur_rt, "OutsideBtn");
    let track_id = parent_id(&blur_rt, lo_id);

    // 4a. 拖拽 LoThumb 期间聚焦从未聚焦过的兄弟 HiThumb：应识别为内部节点，拖拽继续。
    press(&mut blur_rt, track_id, 50.0, 10.0, 0);
    assert_eq!(value_of(&blur_rt, "LoThumb"), "25");
    blur_rt.focus_node(hi_id).expect("focus sibling thumb");
    move_to(&mut blur_rt, 70.0, 10.0, 50);
    release(&mut blur_rt, 70.0, 10.0, 100);
    assert_eq!(value_of(&blur_rt, "LoThumb"), "35");
    assert_eq!(blur_ends.borrow().len(), 1);

    // 4b. 先聚焦 LoThumb（使其已聚焦），再按下拖拽并移焦到 OutsideBtn：必须立即取消拖拽、不提交。
    blur_rt.focus_node(lo_id).expect("pre-focus lo");
    press(&mut blur_rt, track_id, 60.0, 10.0, 200);
    assert_eq!(value_of(&blur_rt, "LoThumb"), "30");
    blur_rt.focus_node(out_id).expect("focus outside");
    move_to(&mut blur_rt, 90.0, 10.0, 250);
    release(&mut blur_rt, 90.0, 10.0, 300);
    assert_eq!(
        value_of(&blur_rt, "LoThumb"),
        "30",
        "external blur after dragging an already-focused thumb must freeze value"
    );
    assert_eq!(
        blur_ends.borrow().len(),
        1,
        "external blur must not emit commit"
    );

    // 5. 拖拽期间 disabled true -> false（不移焦、无指针事件）必须作废原拖拽会话。
    let gate_commits: Rc<RefCell<Vec<f64>>> = Rc::new(RefCell::new(Vec::new()));
    let mut gate_rt = Runtime::with_clock(FakeClock::new());
    gate_rt
        .mount({
            let gate_commits = Rc::clone(&gate_commits);
            move || {
                let dis = signal(false);
                view! {
                    <view>
                        // 非聚焦 <view> 触发点击：不抢走滑块焦点，验证纯门控变化本身即作废拖拽。
                        <view aria:label="ToggleDisNoFocus" on:click={move |_| dis.set(!dis.get())} />
                        <ShadcnSlider
                            value={20.0}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            disabled={dis}
                            thumb_labels={vec![String::from("GateSlider")]}
                            on_value_commit={SliderCommit::single(move |v, _| gate_commits.borrow_mut().push(v))}
                        />
                    </view>
                }
            }
        })
        .expect("mount gate slider");
    let g_thumb = label_id(&gate_rt, "GateSlider");
    let g_track = parent_id(&gate_rt, g_thumb);
    let toggle_dis = label_id(&gate_rt, "ToggleDisNoFocus");
    press(&mut gate_rt, g_track, 60.0, 10.0, 0);
    assert_eq!(value_of(&gate_rt, "GateSlider"), "30");
    assert_eq!(
        gate_rt.focused().and_then(|f| f.label),
        Some(String::from("GateSlider"))
    );
    gate_rt.click_node(toggle_dis).expect("disable mid-drag");
    gate_rt
        .click_node(toggle_dis)
        .expect("re-enable without pointer move");
    move_to(&mut gate_rt, 160.0, 10.0, 100);
    release(&mut gate_rt, 160.0, 10.0, 150);
    assert_eq!(
        value_of(&gate_rt, "GateSlider"),
        "30",
        "transient mid-drag disable without pointer move must cancel the active drag session"
    );
    assert!(gate_commits.borrow().is_empty());

    // 5b. 释放后的 disabled/read_only 信号在 Slider 快照中同样 fail-closed 投影为 true。
    #[derive(Clone, Copy)]
    struct GateSigSlot(Signal<bool>);
    impl PartialEq for GateSigSlot {
        fn eq(&self, _other: &Self) -> bool {
            false
        }
    }

    #[component]
    fn ShortLivedSliderGates(
        dis_slot: Signal<Option<GateSigSlot>>,
        ro_slot: Signal<Option<GateSigSlot>>,
    ) -> MountResult<MountPlan> {
        let local_dis = signal(false);
        let local_ro = signal(false);
        view! {
            <button
                aria:label="CaptureSliderGates"
                on:click={move |_| {
                    dis_slot.set(Some(GateSigSlot(local_dis)));
                    ro_slot.set(Some(GateSigSlot(local_ro)));
                }}
            >"Capture"</button>
        }
    }

    #[component]
    fn StaleGateSlider(
        dis_slot: Signal<Option<GateSigSlot>>,
        ro_slot: Signal<Option<GateSigSlot>>,
    ) -> MountResult<MountPlan> {
        let s_dis = dis_slot.try_get_once().ok().flatten().expect("dis").0;
        let s_ro = ro_slot.try_get_once().ok().flatten().expect("ro").0;
        view! {
            <ShadcnSlider
                value={40.0}
                disabled={Read::from(s_dis)}
                read_only={Read::from(s_ro)}
                thumb_labels={vec![String::from("StaleSlider")]}
            />
        }
    }

    let mut stale_rt = Runtime::with_clock(FakeClock::new());
    stale_rt
        .mount(|| {
            let alive = signal(true);
            let show_slider = signal(false);
            let dis_slot: Signal<Option<GateSigSlot>> = signal(None);
            let ro_slot: Signal<Option<GateSigSlot>> = signal(None);
            view! {
                <view>
                    <Show when={move || alive.get()}>
                        <ShortLivedSliderGates dis_slot={dis_slot} ro_slot={ro_slot} />
                    </Show>
                    <button
                        aria:label="SwapStaleSlider"
                        on:click={move |_| {
                            alive.set(false);
                            show_slider.set(true);
                        }}
                    >"Go"</button>
                    <Show when={move || show_slider.get()}>
                        <StaleGateSlider dis_slot={dis_slot} ro_slot={ro_slot} />
                    </Show>
                </view>
            }
        })
        .expect("mount stale slider");
    stale_rt
        .click_label("CaptureSliderGates")
        .expect("capture slider gates");
    let swap_report = stale_rt
        .click_label("SwapStaleSlider")
        .expect("swap stale slider");
    assert!(
        swap_report.errors().is_empty(),
        "swap stale slider errors: {:?}",
        swap_report.errors()
    );
    let stale_snap = snapshot(&stale_rt);
    let stale_el = element(&stale_snap, "StaleSlider");
    assert!(
        stale_el.disabled(),
        "stale Slider disabled source must fail closed"
    );
    assert_eq!(
        stale_el.semantics().state(SnapshotState::ReadOnly),
        Some(true),
        "stale Slider read_only source must fail closed"
    );

    // 6. 受控 Signal<Vec<f64>> 在 zenui::shadcn::Slider 上动态增减 thumb 数量。
    let mut dyn_rt = Runtime::with_clock(FakeClock::new());
    dyn_rt
        .mount(|| {
            let vals = signal(vec![20.0]);
            view! {
                <view>
                    <button aria:label="ToTwo" on:click={move |_| vals.set(vec![20.0, 80.0])}>"2"</button>
                    <button aria:label="ToOne" on:click={move |_| vals.set(vec![50.0])}>"1"</button>
                    <ShadcnSlider
                        value={vals}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                    />
                </view>
            }
        })
        .expect("mount dynamic thumb slider");
    let _ = dyn_rt.settle_observations().expect("settle 1 thumb");
    let s1 = snapshot(&dyn_rt);
    assert!(s1.find_label("Slider").is_some());
    assert!(s1.find_label("Maximum").is_none());

    dyn_rt.click_label("ToTwo").expect("grow to 2 thumbs");
    let _ = dyn_rt.settle_observations().expect("settle 2 thumbs");
    let s2 = snapshot(&dyn_rt);
    assert_eq!(
        s2.find_label("Minimum").expect("min thumb").text_value(),
        Some("20")
    );
    assert_eq!(
        s2.find_label("Maximum").expect("max thumb").text_value(),
        Some("80")
    );

    dyn_rt.click_label("ToOne").expect("shrink to 1 thumb");
    let _ = dyn_rt.settle_observations().expect("settle 1 thumb again");
    let s3 = snapshot(&dyn_rt);
    assert_eq!(
        s3.find_label("Slider").expect("single thumb").text_value(),
        Some("50")
    );
    assert!(s3.find_label("Maximum").is_none());
}

#[test]
fn slider_controlled_commit_live_disposal_poison_and_drag_lifecycle_regressions() {
    // 1. 受控非收敛滑块：on_value_commit 发射提案最终值而非变更前旧值；取消抑制提交；同步夹取发射夹取后值。
    let commits: Rc<RefCell<Vec<Vec<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let clamp_commits: Rc<RefCell<Vec<Vec<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let ctrl = SliderController::new();
    let mut ctrl_rt = Runtime::with_clock(FakeClock::new());
    ctrl_rt
        .mount({
            let commits = Rc::clone(&commits);
            let clamp_commits = Rc::clone(&clamp_commits);
            let ctrl = ctrl.clone();
            move || {
                let raw = signal(20.0);
                let cancel_next = signal(false);
                let ctx = SliderContext::builder(raw)
                    .min(0.0)
                    .max(100.0)
                    .step(5.0)
                    .on_value_change(move |_: &[f64], d: SliderChangeDetails| {
                        if cancel_next.try_get_once().unwrap_or(false) {
                            d.cancel();
                        }
                    })
                    .on_value_commit(move |vals: &[f64], _| {
                        commits.borrow_mut().push(vals.to_vec());
                    })
                    .build();

                let clamped = signal(20.0);
                let clamp_ctx = SliderContext::builder(clamped)
                    .min(0.0)
                    .max(100.0)
                    .step(5.0)
                    .on_value_change(move |vals: &[f64], _| {
                        clamped.set(vals[0].min(30.0));
                    })
                    .on_value_commit(move |vals: &[f64], _| {
                        clamp_commits.borrow_mut().push(vals.to_vec());
                    })
                    .build();

                let c_run = ctrl.clone();
                view! {
                    <view>
                        <button aria:label="ToggleCancel" on:click={move |_| cancel_next.set(!cancel_next.get())}>"Cancel"</button>
                        <button aria:label="CtrlSet75" on:click={move |_| {
                            let _ = c_run.set_values(&[75.0]);
                        }}>"Set75"</button>
                        <Slider context={ctx} controller={ctrl}>
                            <SliderControl context={ctx} aria:label="NCControl">
                                <SliderTrack context={ctx}>
                                    <SliderIndicator context={ctx} />
                                    <SliderThumb context={ctx} index={0usize} aria:label="NCThumb" />
                                </SliderTrack>
                            </SliderControl>
                        </Slider>
                        <Slider context={clamp_ctx}>
                            <SliderControl context={clamp_ctx} aria:label="ClampControl">
                                <SliderTrack context={clamp_ctx}>
                                    <SliderIndicator context={clamp_ctx} />
                                    <SliderThumb context={clamp_ctx} index={0usize} aria:label="ClampThumb" />
                                </SliderTrack>
                            </SliderControl>
                        </Slider>
                    </view>
                }
            }
        })
        .expect("mount controlled commit slider");

    let snap = snapshot(&ctrl_rt);
    let nc_control = element(&snap, "NCControl").id();
    let nc_thumb = element(&snap, "NCThumb").id();
    let clamp_thumb = element(&snap, "ClampThumb").id();

    // 键盘 ArrowRight：raw 保持 20，但 on_value_commit 收到提案值 [25.0]。
    ctrl_rt.focus_node(nc_thumb).expect("focus");
    ctrl_rt
        .keydown_node(nc_thumb, Key::ArrowRight)
        .expect("arrow right");
    assert_eq!(*commits.borrow(), vec![vec![25.0]]);

    // 指针拖拽（按下 50% -> 拖到 80% -> 抬起）：on_value_commit 收到提案最终值 [80.0]。
    let _ = ctrl_rt.dispatch_pointer(pointer_input(
        &ctrl_rt,
        PointerEventKind::Down,
        100.0,
        12.0,
        Some(hit(nc_control, TRACK)),
        10,
    ));
    let _ = ctrl_rt.dispatch_pointer(pointer_input(
        &ctrl_rt,
        PointerEventKind::Move,
        160.0,
        12.0,
        Some(hit(nc_control, TRACK)),
        20,
    ));
    let _ = ctrl_rt.dispatch_pointer(pointer_input(
        &ctrl_rt,
        PointerEventKind::Up,
        160.0,
        12.0,
        Some(hit(nc_control, TRACK)),
        30,
    ));
    assert_eq!(*commits.borrow(), vec![vec![25.0], vec![80.0]]);

    // UIA / input 写入：收到提案值 [60.0]。
    ctrl_rt.input("NCThumb", "60").expect("uia input");
    assert_eq!(*commits.borrow(), vec![vec![25.0], vec![80.0], vec![60.0]]);

    // 控制器 set_values：收到提案值 [75.0]。
    ctrl_rt.click_label("CtrlSet75").expect("set 75");
    assert_eq!(
        *commits.borrow(),
        vec![vec![25.0], vec![80.0], vec![60.0], vec![75.0]]
    );

    // 取消 on_value_change 时抑制 on_value_commit。
    ctrl_rt.click_label("ToggleCancel").expect("enable cancel");
    ctrl_rt
        .keydown_node(nc_thumb, Key::End)
        .expect("canceled end");
    assert_eq!(commits.borrow().len(), 4);

    // 同步夹取型受控滑块：End 提案 100，父级同步夹到 30，commit 收到夹取后的 [30.0]。
    ctrl_rt.focus_node(clamp_thumb).expect("focus clamp");
    ctrl_rt
        .keydown_node(clamp_thumb, Key::End)
        .expect("end clamp");
    assert_eq!(*clamp_commits.borrow(), vec![vec![30.0]]);

    // 2. 存活期动态门控信号销毁（含拖拽中自动取消）+ 毒化 Memo<bool> 失败关闭与恢复。
    #[derive(Clone, Copy)]
    struct LiveGateSig(Signal<bool>);
    impl PartialEq for LiveGateSig {
        fn eq(&self, _: &Self) -> bool {
            false
        }
    }
    #[component]
    fn LiveGateOwner(slot: Signal<Option<LiveGateSig>>) -> MountResult<MountPlan> {
        let local_dis = signal(false);
        view! {
            <button aria:label="CapGate" on:click={move |_| slot.set(Some(LiveGateSig(local_dis)))}>"Cap"</button>
        }
    }
    #[component]
    fn LiveGateSlider(slot: Signal<Option<LiveGateSig>>) -> MountResult<MountPlan> {
        let dis = slot.try_get_once().ok().flatten().expect("dis").0;
        let ctx = SliderContext::builder(40.0)
            .disabled(Read::from(dis))
            .build();
        view! {
            <Slider context={ctx} aria:label="LiveGateRoot">
                <SliderControl context={ctx} aria:label="LiveGateControl">
                    <SliderTrack context={ctx}>
                        <SliderIndicator context={ctx} />
                        <SliderThumb context={ctx} index={0usize} aria:label="LiveGateThumb" />
                    </SliderTrack>
                </SliderControl>
            </Slider>
        }
    }

    let mut live_rt = Runtime::with_clock(FakeClock::new());
    live_rt
        .mount(|| {
            let alive = signal(true);
            let show_slider = signal(false);
            let slot: Signal<Option<LiveGateSig>> = signal(None);
            view! {
                <view>
                    <Show when={move || alive.get()}>
                        <LiveGateOwner slot={slot} />
                    </Show>
                    <button aria:label="ShowLiveSlider" on:click={move |_| show_slider.set(true)}>"Show"</button>
                    <button aria:label="KillLiveGate" on:click={move |_| alive.set(false)}>"Kill"</button>
                    <Show when={move || show_slider.get()}>
                        <LiveGateSlider slot={slot} />
                    </Show>
                </view>
            }
        })
        .expect("mount live gate slider");

    live_rt.click_label("CapGate").expect("cap");
    live_rt
        .click_label("ShowLiveSlider")
        .expect("show live slider");
    let s0 = snapshot(&live_rt);
    assert!(!element(&s0, "LiveGateThumb").disabled());
    let ctrl_id = element(&s0, "LiveGateControl").id();
    let _ = live_rt.dispatch_pointer(pointer_input(
        &live_rt,
        PointerEventKind::Down,
        100.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        10,
    ));
    assert_eq!(
        element(&snapshot(&live_rt), "LiveGateRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    // 拖拽途中销毁 disabled 信号：同 turn 发布 disabled=true，观察结算立即取消活动拖拽。
    live_rt.click_label("KillLiveGate").expect("kill live gate");
    assert!(element(&snapshot(&live_rt), "LiveGateThumb").disabled());
    let _ = live_rt.settle_observations().expect("settle cancel drag");
    assert_eq!(
        element(&snapshot(&live_rt), "LiveGateRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    // 2b. 毒化 Memo<bool> 在 Slider 上失败关闭且恢复后重新解锁。
    let mut poison_rt = Runtime::with_clock(FakeClock::new());
    poison_rt
        .mount(|| {
            let boom = signal(false);
            let bad_dis = memo(move || {
                if boom.get() {
                    panic!("slider disabled boom");
                }
                false
            });
            let bad_ro = memo(move || {
                if boom.get() {
                    panic!("slider readonly boom");
                }
                false
            });
            let ctx = SliderContext::builder(50.0)
                .disabled(bad_dis)
                .read_only(Read::from(bad_ro))
                .build();
            view! {
                <view>
                    <button aria:label="BreakSlider" on:click={move |_| boom.set(true)}>"Break"</button>
                    <button aria:label="HealSlider" on:click={move |_| boom.set(false)}>"Heal"</button>
                    <Slider context={ctx}>
                        <SliderControl context={ctx}>
                            <SliderTrack context={ctx}>
                                <SliderIndicator context={ctx} />
                                <SliderThumb context={ctx} index={0usize} aria:label="PoisonSliderThumb" />
                            </SliderTrack>
                        </SliderControl>
                    </Slider>
                </view>
            }
        })
        .expect("mount poisoned slider");
    assert!(!element(&snapshot(&poison_rt), "PoisonSliderThumb").disabled());
    poison_rt.click_label("BreakSlider").expect("poison slider");
    let ps1 = snapshot(&poison_rt);
    assert!(element(&ps1, "PoisonSliderThumb").disabled());
    assert_eq!(
        element(&ps1, "PoisonSliderThumb")
            .semantics()
            .state(SnapshotState::ReadOnly),
        Some(true)
    );
    let thumb_id = element(&ps1, "PoisonSliderThumb").id();
    let _ = poison_rt.keydown_node(thumb_id, Key::ArrowRight);
    assert_eq!(
        element(&snapshot(&poison_rt), "PoisonSliderThumb").text_value(),
        Some("50")
    );
    poison_rt.click_label("HealSlider").expect("heal slider");
    let ps2 = snapshot(&poison_rt);
    assert!(!element(&ps2, "PoisonSliderThumb").disabled());
    poison_rt.focus_node(thumb_id).expect("focus healed slider");
    poison_rt
        .keydown_node(thumb_id, Key::ArrowRight)
        .expect("step healed slider");
    assert_eq!(
        element(&snapshot(&poison_rt), "PoisonSliderThumb").text_value(),
        Some("51")
    );

    // 3. 拖拽生命周期边界：无关指针 2 Up 不得清除门控作废标记；Move 回调禁用立刻释放捕获；
    //    拖拽中卸载 SliderControl 不报错且幸存 Slider 立即清除 data-dragging。
    let edge_commits = Rc::new(Cell::new(0_u32));
    let mut edge_rt = Runtime::with_clock(FakeClock::new());
    edge_rt
        .mount({
            let edge_commits = Rc::clone(&edge_commits);
            move || {
                let dis = signal(false);
                let disable_on_move = signal(false);
                let show_control = signal(true);
                let ctx = SliderContext::builder(20.0)
                    .disabled(dis)
                    .on_value_change(move |_: &[f64], d: SliderChangeDetails| {
                        if d.reason() == ChangeReason::Drag
                            && disable_on_move.try_get_once().unwrap_or(false)
                        {
                            dis.set(true);
                        }
                    })
                    .on_value_commit(move |_: &[f64], _| {
                        edge_commits.set(edge_commits.get() + 1);
                    })
                    .build();
                view! {
                    <view>
                        <button aria:label="SetDisTrue" on:click={move |_| dis.set(true)}>"DisTrue"</button>
                        <button aria:label="SetDisFalse" on:click={move |_| dis.set(false)}>"DisFalse"</button>
                        <button aria:label="EnableDisOnMove" on:click={move |_| disable_on_move.set(true)}>"DisOnMove"</button>
                        <button aria:label="ResetDis" on:click={move |_| {
                            disable_on_move.set(false);
                            dis.set(false);
                        }}>"Reset"</button>
                        <button aria:label="HideControl" on:click={move |_| show_control.set(false)}>"HideCtrl"</button>
                        <button aria:label="ShowControl" on:click={move |_| show_control.set(true)}>"ShowCtrl"</button>
                        <Slider context={ctx} aria:label="EdgeRoot">
                            <Show when={move || show_control.get()}>
                                <SliderControl context={ctx} aria:label="EdgeControl">
                                    <SliderTrack context={ctx}>
                                        <SliderIndicator context={ctx} />
                                        <SliderThumb context={ctx} index={0usize} aria:label="EdgeThumb" />
                                    </SliderTrack>
                                </SliderControl>
                            </Show>
                            <SliderValue context={ctx} aria:label="EdgeValue" />
                        </Slider>
                    </view>
                }
            }
        })
        .expect("mount edge lifecycle slider");

    let edge_ctrl = element(&snapshot(&edge_rt), "EdgeControl").id();
    // 3a. Pointer 1 按下 -> Turn 1 dis=true（不跑 settle_observations，仅 memo 标作废）->
    //     Turn 2 dis=false -> 无关 pointer 2 Up（不得清除作废标志）-> Pointer 1 Up：必须零提交！
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Down,
        80.0,
        12.0,
        Some(hit(edge_ctrl, TRACK)),
        10,
    ));
    edge_rt.click_label("SetDisTrue").expect("dis true");
    edge_rt.click_label("SetDisFalse").expect("dis false");
    let mut stray_up = PointerInput::new(
        PointerEventKind::Up,
        2,
        PointerType::Touch,
        Point::new(80.0, 12.0),
    )
    .with_hit_path(Some(hit(edge_ctrl, TRACK)));
    stray_up = stray_up.with_button(Some(MouseButton::Primary));
    let _ = edge_rt.dispatch_pointer(stray_up);
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Up,
        120.0,
        12.0,
        Some(hit(edge_ctrl, TRACK)),
        30,
    ));
    assert_eq!(
        edge_commits.get(),
        0,
        "stray pointer-2 Up must not clear drag_invalidated_by_gate before pointer-1 Up"
    );
    // 3b. Move 回调内禁用立即取消并释放捕获，后续 Up 不提交。
    edge_rt
        .click_label("EnableDisOnMove")
        .expect("arm dis on move");
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Down,
        80.0,
        12.0,
        Some(hit(edge_ctrl, TRACK)),
        40,
    ));
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Move,
        140.0,
        12.0,
        Some(hit(edge_ctrl, TRACK)),
        50,
    ));
    assert_eq!(
        element(&snapshot(&edge_rt), "EdgeRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "disabling slider inside Move callback must cancel drag immediately"
    );
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Up,
        140.0,
        12.0,
        Some(hit(edge_ctrl, TRACK)),
        60,
    ));
    assert_eq!(
        edge_commits.get(),
        0,
        "canceled Move drag must not commit on Up"
    );

    // 3b. 拖拽中卸载 SliderControl：零 cleanup Signal::set 错误且幸存 Slider 立刻发布 data-dragging=false。
    edge_rt.click_label("ResetDis").expect("reset dis");
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Down,
        100.0,
        12.0,
        Some(hit(edge_ctrl, TRACK)),
        70,
    ));
    assert_eq!(
        element(&snapshot(&edge_rt), "EdgeRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let hide_report = edge_rt
        .click_label("HideControl")
        .expect("hide control mid-drag");
    assert!(
        hide_report.errors().is_empty(),
        "unmounting SliderControl mid-drag must not produce cleanup errors: {:?}",
        hide_report.errors()
    );
    assert_eq!(
        element(&snapshot(&edge_rt), "EdgeRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "surviving Slider root must clear data-dragging in same turn when SliderControl unmounts"
    );

    // 3c. 重挂 SliderControl 后再次拖拽同一个 thumb 0：不得命中 dragging_thumb 等值写跳过，
    // `data-dragging` 必须重新发布为 `true` 并在抬起后清零。
    edge_rt
        .click_label("ShowControl")
        .expect("remount control after mid-drag unmount");
    let remounted_ctrl = element(&snapshot(&edge_rt), "EdgeControl").id();
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Down,
        120.0,
        12.0,
        Some(hit(remounted_ctrl, TRACK)),
        80,
    ));
    assert_eq!(
        element(&snapshot(&edge_rt), "EdgeRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "remounted SliderControl dragging same thumb 0 must publish data-dragging=true"
    );
    let _ = edge_rt.dispatch_pointer(pointer_input(
        &edge_rt,
        PointerEventKind::Up,
        120.0,
        12.0,
        Some(hit(remounted_ctrl, TRACK)),
        90,
    ));
    assert_eq!(
        element(&snapshot(&edge_rt), "EdgeRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );
}

#[test]
fn slider_thumb_count_invariants_for_each_thumb_interleaving_and_duplicate_thumbs() {
    // 1. 定长双 thumb 滑块拒绝长度不匹配的 set_values（不留下发布 value < value-min 的幽灵 thumb）。
    let ctrl = SliderController::new();
    let results: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
    let mut fixed_rt = Runtime::with_clock(FakeClock::new());
    fixed_rt
        .mount({
            let ctrl = ctrl.clone();
            let results = Rc::clone(&results);
            move || {
                let c = ctrl.clone();
                view! {
                    <view>
                        <button aria:label="TryMismatch" on:click={move |_| {
                            let mut log = results.borrow_mut();
                            log.push(c.set_values(&[50.0]));
                            log.push(c.set_values(&[10.0, 50.0, 90.0]));
                            log.push(c.set_values(&[30.0, 70.0]));
                        }}>"Mismatch"</button>
                        <ShadcnSlider
                            value={(20.0, 80.0)}
                            min={0.0}
                            max={100.0}
                            step={5.0}
                            min_steps_between_thumbs={2u32}
                            controller={ctrl}
                        />
                    </view>
                }
            }
        })
        .expect("mount fixed 2-thumb slider");
    fixed_rt.click_label("TryMismatch").expect("try mismatch");
    assert_eq!(*results.borrow(), vec![false, false, true]);
    let fixed_snap = snapshot(&fixed_rt);
    assert_eq!(element(&fixed_snap, "Minimum").text_value(), Some("30"));
    assert_eq!(element(&fixed_snap, "Maximum").text_value(), Some("70"));

    // 2. `<Show>` 内挂载动态 Vec 滑块（零 StructureWriteRejected）、交错 dispatch_tick / settle_observations、
    //    超额增长超过 can_fit_thumbs 仍保证 value-min <= value <= value-max，且缩容后焦点代理回落到 thumb 0。
    let mut dyn_rt = Runtime::with_clock(FakeClock::new());
    dyn_rt
        .mount(|| {
            let show_slider = signal(false);
            let vals = signal(vec![0.0, 60.0]);
            let ctx = SliderContext::builder(vals)
                .min(0.0)
                .max(100.0)
                .step(10.0)
                .min_steps_between_thumbs(4)
                .build();
            view! {
                <view>
                    <button aria:label="MountDyn" on:click={move |_| show_slider.set(true)}>"Mount"</button>
                    <button aria:label="GrowTo4" on:click={move |_| vals.set(vec![0.0, 60.0, 80.0, 100.0])}>"Grow4"</button>
                    <button aria:label="DragSameLen" on:click={move |_| vals.set(vec![10.0, 60.0, 80.0, 100.0])}>"Drag4"</button>
                    <button aria:label="ShrinkTo1" on:click={move |_| vals.set(vec![40.0])}>"Shrink1"</button>
                    <Show when={move || show_slider.get()}>
                        <Slider context={ctx}>
                            <SliderControl context={ctx} aria:label="DynCtrl">
                                <SliderTrack context={ctx}>
                                    <SliderIndicator context={ctx} />
                                    {zenui::view::Children::from(move || {
                                        ctx.for_each_thumb(move |index| {
                                            let lbl = format!("DynThumb{index}");
                                            view! { <SliderThumb context={ctx} index={index} aria:label={once(lbl)} /> }
                                        })
                                    })}
                                </SliderTrack>
                            </SliderControl>
                        </Slider>
                    </Show>
                </view>
            }
        })
        .expect("mount show wrapper");

    let mount_report = dyn_rt
        .click_label("MountDyn")
        .expect("mount dyn under show");
    assert!(
        mount_report.errors().is_empty(),
        "for_each_thumb under Show must not trigger StructureWriteRejected: {:?}",
        mount_report.errors()
    );
    let _ = dyn_rt.settle_observations().expect("settle initial");

    // 聚焦 thumb 1 以便稍后验证缩容到 1 个 thumb 时的焦点代理回落。
    let thumb1_id = element(&snapshot(&dyn_rt), "DynThumb1").id();
    dyn_rt.focus_node(thumb1_id).expect("focus thumb 1");

    // 增长到 4 个 thumb（超出 can_fit_thumbs(4)）：live memo 推进 schedule_revision，
    // 随后用 dispatch_tick() 驱动同步（交错测试！）。
    let rev_before = dyn_rt.schedule_revision();
    dyn_rt.click_label("GrowTo4").expect("grow to 4");
    assert!(
        dyn_rt.schedule_revision() > rev_before,
        "growing dynamic thumb count must advance schedule_revision via live memo"
    );
    let tick_report = dyn_rt.dispatch_tick().expect("tick mount extra thumbs");
    assert!(
        tick_report.errors().is_empty(),
        "infeasible dynamic Vec growth must mount cleanly without MountError: {:?}",
        tick_report.errors()
    );
    let s_four = snapshot(&dyn_rt);
    for idx in 0..4 {
        let el = element(&s_four, &format!("DynThumb{idx}"));
        let v: f64 = el.text_value().expect("value").parse().expect("f64");
        let vr = el.semantics().value_range().expect("value_range");
        let lo = vr.min().expect("min");
        let hi = vr.max().expect("max");
        assert!(
            lo <= v && v <= hi,
            "DynThumb{idx} violated UIA RangeValue invariant: min={lo}, value={v}, max={hi}"
        );
    }

    // 同长度改值不得推进 schedule_revision，且 settle_observations 零错误、无额外帧变更。
    let rev_after_grow = dyn_rt.schedule_revision();
    dyn_rt.click_label("DragSameLen").expect("drag same len");
    assert_eq!(
        dyn_rt.schedule_revision(),
        rev_after_grow,
        "same-length value update must not reschedule dynamic thumb reconciliation"
    );
    let idle_settle = dyn_rt.settle_observations().expect("idle settle");
    assert!(idle_settle.errors().is_empty());
    assert!(
        !idle_settle.changed(),
        "same-length value update must not trigger extra thumb reconciliation"
    );

    // 紧接着经 settle_observations() 缩回 1 个 thumb（先前由 dispatch_tick 增长）：不得遗留幽灵 thumb！
    dyn_rt.click_label("ShrinkTo1").expect("shrink to 1");
    let shrink_settle = dyn_rt.settle_observations().expect("settle shrink");
    assert!(shrink_settle.errors().is_empty());
    let s_one = snapshot(&dyn_rt);
    assert!(s_one.find_label("DynThumb0").is_some());
    assert!(
        s_one.find_label("DynThumb2").is_none() && s_one.find_label("DynThumb3").is_none(),
        "interleaved dispatch_tick grow + settle_observations shrink must unmount extra thumbs"
    );

    // 聚焦控制区：last_active_thumb 曾为 1（现已卸载），应回落聚焦到 DynThumb0。
    let ctrl_id = element(&s_one, "DynCtrl").id();
    dyn_rt.focus_node(ctrl_id).expect("focus control proxy");
    assert_eq!(
        dyn_rt.focused().and_then(|f| f.label),
        Some(String::from("DynThumb0")),
        "control focus proxy must fall back to thumb 0 after dynamic shrink"
    );

    // 3. 重复 SliderThumb 索引被拒绝，而合法 `<Show>` 分支替换同索引 thumb 顺利通过。
    let mut dup_thumb_rt = Runtime::with_clock(FakeClock::new());
    let dup_err = dup_thumb_rt
        .mount(|| {
            let ctx = SliderContext::new(50.0);
            view! {
                <Slider context={ctx}>
                    <SliderControl context={ctx}>
                        <SliderTrack context={ctx}>
                            <SliderThumb context={ctx} index={0usize} aria:label="T0A" />
                            <SliderThumb context={ctx} index={0usize} aria:label="T0B" />
                        </SliderTrack>
                    </SliderControl>
                </Slider>
            }
        })
        .expect_err("duplicate SliderThumb index must be rejected");
    assert!(matches!(dup_err, MountError::Component("SliderThumb")));

    let mut swap_thumb_rt = Runtime::with_clock(FakeClock::new());
    swap_thumb_rt
        .mount(|| {
            let alt = signal(false);
            let ctx = SliderContext::new(50.0);
            view! {
                <view>
                    <button aria:label="SwapThumb0" on:click={move |_| alt.set(true)}>"Swap"</button>
                    <Slider context={ctx}>
                        <SliderControl context={ctx}>
                            <SliderTrack context={ctx}>
                                <Show
                                    when={move || alt.get()}
                                    fallback={move || view! { <SliderThumb context={ctx} index={0usize} aria:label="ThumbOld" /> }}
                                >
                                    <SliderThumb context={ctx} index={0usize} aria:label="ThumbNew" />
                                </Show>
                            </SliderTrack>
                        </SliderControl>
                    </Slider>
                </view>
            }
        })
        .expect("mount swap thumb");
    let swap_res = swap_thumb_rt.click_label("SwapThumb0").expect("swap thumb");
    assert!(
        swap_res.errors().is_empty(),
        "valid Show swap reusing SliderThumb index 0 must succeed: {:?}",
        swap_res.errors()
    );
    assert!(snapshot(&swap_thumb_rt).find_label("ThumbNew").is_some());
    assert!(snapshot(&swap_thumb_rt).find_label("ThumbOld").is_none());

    // 4. 越界 SliderThumb 索引（无论定长还是动态 Vec）在挂载期显式拒绝，不挂载幽灵 thumb。
    let mut oob_fixed_rt = Runtime::with_clock(FakeClock::new());
    let oob_fixed_err = oob_fixed_rt
        .mount(|| {
            let ctx = SliderContext::new((20.0, 80.0));
            view! {
                <Slider context={ctx}>
                    <SliderControl context={ctx}>
                        <SliderTrack context={ctx}>
                            <SliderThumb context={ctx} index={0usize} aria:label="T0" />
                            <SliderThumb context={ctx} index={1usize} aria:label="T1" />
                            <SliderThumb context={ctx} index={2usize} aria:label="T2Oob" />
                        </SliderTrack>
                    </SliderControl>
                </Slider>
            }
        })
        .expect_err("out-of-range SliderThumb index on fixed slider must fail");
    assert!(matches!(
        oob_fixed_err,
        MountError::Component("SliderThumb")
    ));

    let mut oob_dyn_rt = Runtime::with_clock(FakeClock::new());
    let oob_dyn_err = oob_dyn_rt
        .mount(|| {
            let vals = signal(vec![50.0]);
            let ctx = SliderContext::new(vals);
            view! {
                <Slider context={ctx}>
                    <SliderControl context={ctx}>
                        <SliderTrack context={ctx}>
                            <SliderThumb context={ctx} index={0usize} aria:label="DT0" />
                            <SliderThumb context={ctx} index={1usize} aria:label="DT1Oob" />
                        </SliderTrack>
                    </SliderControl>
                </Slider>
            }
        })
        .expect_err("out-of-range SliderThumb index on dynamic slider must fail");
    assert!(matches!(oob_dyn_err, MountError::Component("SliderThumb")));

    // 5. SliderController + SliderControl 跨 `<Show>` 替换与失败拟议回滚保持存活，
    // 事件中调用缓存的 `ctx.values()` 零 CreationError，重入 `SliderChange` fail-closed。
    let s_ctrl = SliderController::new();
    let event_vals: Rc<RefCell<Vec<Vec<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut life_rt = Runtime::with_clock(FakeClock::new());
    life_rt
        .mount({
            let s_ctrl = s_ctrl.clone();
            let event_vals = Rc::clone(&event_vals);
            move || {
                let swap = signal(false);
                let fail = signal(false);
                let ctx = SliderContext::new(40.0);
                let bad = SliderContext::builder(0.0).min(10.0).max(0.0).build();
                let (c1, c2, c3) = (s_ctrl.clone(), s_ctrl.clone(), s_ctrl.clone());
                let swap_show = zenui::view::Children::from(move || {
                    let (c1, c2) = (c1.clone(), c2.clone());
                    Ok(MountPlan::new(vec![zenui::view::show(
                        swap,
                        move || {
                            let c = c2.clone();
                            view! {
                                <Slider context={ctx} controller={c} aria:label="SNewRoot">
                                    <SliderControl context={ctx} aria:label="SNewCtrl">
                                        <SliderTrack context={ctx}>
                                            <SliderThumb context={ctx} index={0usize} aria:label="SNewThumb" />
                                        </SliderTrack>
                                    </SliderControl>
                                </Slider>
                            }
                        },
                        Some(zenui::view::ChildrenFactory::from(move || {
                            let c = c1.clone();
                            view! {
                                <Slider context={ctx} controller={c} aria:label="SOldRoot">
                                    <SliderControl context={ctx} aria:label="SOldCtrl">
                                        <SliderTrack context={ctx}>
                                            <SliderThumb context={ctx} index={0usize} aria:label="SOldThumb" />
                                        </SliderTrack>
                                    </SliderControl>
                                </Slider>
                            }
                        })),
                    )]))
                });
                let fail_show = zenui::view::Children::from(move || {
                    let c3 = c3.clone();
                    Ok(MountPlan::new(vec![zenui::view::show(
                        fail,
                        move || {
                            let c = c3.clone();
                            view! {
                                <view>
                                    <Slider context={ctx} controller={c} aria:label="SFailRoot">
                                        <SliderControl context={ctx} aria:label="SFailCtrl" />
                                    </Slider>
                                    <Slider context={bad} />
                                </view>
                            }
                        },
                        None,
                    )]))
                });
                let vals_sink = Rc::clone(&event_vals);
                view! {
                    <view>
                        <button aria:label="SwapSlider" on:click={move |_| swap.set(true)}>"Swap"</button>
                        <button aria:label="FailSlider" on:click={move |_| fail.set(!fail.get())}>"Fail"</button>
                        <button
                            aria:label="ReadSliderVals"
                            on:click={move |_| {
                                vals_sink.borrow_mut().push(ctx.values().read_once().unwrap());
                            }}
                        >"Read"</button>
                        {swap_show}
                        {fail_show}
                    </view>
                }
            }
        })
        .expect("mount slider lifecycle");

    assert!(
        life_rt
            .click_label("SwapSlider")
            .expect("swap")
            .errors()
            .is_empty()
    );
    assert!(
        !life_rt
            .click_label("FailSlider")
            .expect("fail")
            .errors()
            .is_empty()
    );
    let _ = life_rt.click_label("FailSlider").expect("clear fail");
    assert!(
        s_ctrl.is_attached(),
        "SliderController must stay attached after Show swap and failed speculative rollback"
    );
    let ctrl_id = element(&snapshot(&life_rt), "SNewCtrl").id();
    let _ = life_rt.dispatch_pointer(pointer_input(
        &life_rt,
        PointerEventKind::Down,
        150.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        10,
    ));
    assert_eq!(
        element(&snapshot(&life_rt), "SNewRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "failed speculative SliderControl rollback must not wipe surviving control_alives"
    );
    let _ = life_rt.dispatch_pointer(pointer_input(
        &life_rt,
        PointerEventKind::Up,
        150.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        20,
    ));
    let read_rep = life_rt.click_label("ReadSliderVals").expect("read vals");
    assert!(
        read_rep.errors().is_empty(),
        "cached SliderContext::values() inside event handler must not produce CreationError: {:?}",
        read_rep.errors()
    );
    assert_eq!(*event_vals.borrow(), vec![vec![75.0]]);

    // 6. 重入共享 SliderChange fail-closed。
    let ctrl_b = SliderController::new();
    let nested_ok = Rc::new(Cell::new(true));
    let mut reent_s = Runtime::with_clock(FakeClock::new());
    reent_s
        .mount({
            let ctrl_b = ctrl_b.clone();
            let nested_ok = Rc::clone(&nested_ok);
            move || {
                let shared = SliderChange::new({
                    let ctrl_b = ctrl_b.clone();
                    let nested_ok = Rc::clone(&nested_ok);
                    move |_, _| {
                        nested_ok.set(ctrl_b.set_values(&[80.0]));
                    }
                });
                let ctx_a = SliderContext::builder(10.0)
                    .on_value_change(shared.clone())
                    .build();
                let ctx_b = SliderContext::builder(20.0)
                    .on_value_change(shared)
                    .build();
                view! {
                    <view>
                        <Slider context={ctx_a}>
                            <SliderControl context={ctx_a}>
                                <SliderTrack context={ctx_a}>
                                    <SliderThumb context={ctx_a} index={0usize} aria:label="ReentSA" />
                                </SliderTrack>
                            </SliderControl>
                        </Slider>
                        <Slider context={ctx_b} controller={ctrl_b}>
                            <SliderControl context={ctx_b}>
                                <SliderTrack context={ctx_b}>
                                    <SliderThumb context={ctx_b} index={0usize} aria:label="ReentSB" />
                                </SliderTrack>
                            </SliderControl>
                        </Slider>
                    </view>
                }
            }
        })
        .expect("mount reentrant slider");

    let sa = element(&snapshot(&reent_s), "ReentSA").id();
    reent_s.focus_node(sa).expect("focus sa");
    reent_s.keydown_node(sa, Key::ArrowRight).expect("step sa");
    assert!(
        !nested_ok.get(),
        "reentrant SliderChange set_values must return false"
    );
    assert_eq!(
        element(&snapshot(&reent_s), "ReentSB").text_value(),
        Some("20")
    );
}

#[test]
fn slider_unmounting_active_thumb_mid_drag_clears_dragging_and_blocks_commit() {
    use zenui::ui::SliderValues;
    type CommitRecord = (Vec<f64>, Option<usize>);
    let commits: Rc<RefCell<Vec<CommitRecord>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let commits = Rc::clone(&commits);
        move || {
            let vals = signal(vec![20.0, 80.0]);
            let ctx = SliderContext::builder(SliderValues::controlled(vals))
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .on_value_change(SliderChange::new(move |next, _| {
                    vals.set(next.to_vec());
                }))
                .on_value_commit(SliderCommit::new(move |final_v, details| {
                    commits
                        .borrow_mut()
                        .push((final_v.to_vec(), details.thumb()));
                }))
                .build();
            let thumbs = zenui::view::Children::from(move || {
                ctx.for_each_thumb(move |idx| {
                    let label = once(format!("LiveThumb{idx}"));
                    view! { <SliderThumb context={ctx} index={idx} aria:label={label} /> }
                })
            });
            view! {
                <view>
                    <Slider context={ctx} aria:label="ShrinkDragRoot">
                        <SliderControl context={ctx} aria:label="ShrinkDragCtrl">
                            <SliderTrack context={ctx}>
                                <SliderIndicator context={ctx} />
                                {thumbs}
                            </SliderTrack>
                        </SliderControl>
                    </Slider>
                    <button
                        aria:label="ShrinkMidDrag"
                        on:click={move |_| vals.set(vec![20.0])}
                    >"Shrink"</button>
                </view>
            }
        }
    })
    .expect("mount dynamic shrink drag");

    let ctrl_id = element(&snapshot(&rt), "ShrinkDragCtrl").id();
    // 按下靠近 thumb 1（85%）开始拖拽 thumb 1。
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Down,
        170.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        10,
    ));
    assert_eq!(
        element(&snapshot(&rt), "ShrinkDragRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "drag must start active on thumb 1"
    );

    // 拖拽途中缩容卸载 thumb 1：零错误且同一 turn 内 data-dragging 立即翻回 false。
    let shrink_rep = rt.click_label("ShrinkMidDrag").expect("shrink");
    assert!(shrink_rep.errors().is_empty(), "{:?}", shrink_rep.errors());
    let settle_rep = rt.settle_observations().expect("settle shrink");
    assert!(settle_rep.errors().is_empty(), "{:?}", settle_rep.errors());
    assert!(snapshot(&rt).find_label("LiveThumb1").is_none());
    assert_eq!(
        element(&snapshot(&rt), "ShrinkDragRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "unmounting active thumb mid-drag must clear data-dragging in the same turn"
    );

    // 后续指针 Move / Up 不得再派发 on_value_commit，且幸存 thumb 0 的键盘步进立即可用。
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Move,
        180.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        20,
    ));
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Up,
        180.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        30,
    ));
    assert!(
        commits.borrow().is_empty(),
        "releasing pointer after active thumb unmounted must not emit stale on_value_commit: {:?}",
        commits.borrow()
    );

    let thumb0 = element(&snapshot(&rt), "LiveThumb0").id();
    rt.focus_node(thumb0).expect("focus thumb 0");
    rt.keydown_node(thumb0, Key::ArrowRight)
        .expect("step thumb 0");
    assert_eq!(
        element(&snapshot(&rt), "LiveThumb0").text_value(),
        Some("21"),
        "surviving thumb 0 keyboard navigation must not be blocked by cancelled drag"
    );
}

#[test]
fn slider_overlapping_thumbs_picked_vs_pending_shrink_symmetry() {
    use zenui::ui::SliderValues;

    type CommitRecord = (Vec<f64>, Option<usize>);
    let commits: Rc<RefCell<Vec<CommitRecord>>> = Rc::new(RefCell::new(Vec::new()));
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount({
        let commits = Rc::clone(&commits);
        move || {
            let vals = signal(vec![50.0, 50.0]);
            let ctx = SliderContext::builder(SliderValues::controlled(vals))
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .on_value_change(SliderChange::new(move |next, _| {
                    vals.set(next.to_vec());
                }))
                .on_value_commit(SliderCommit::new(move |final_vals, d| {
                    commits
                        .borrow_mut()
                        .push((final_vals.to_vec(), d.thumb()));
                }))
                .build();
            let thumbs = zenui::view::Children::from(move || {
                ctx.for_each_thumb(move |index| {
                    let label = once(format!("OverlapThumb{index}"));
                    view! { <SliderThumb context={ctx} index={index} aria:label={label} /> }
                })
            });
            view! {
                <view>
                    <Slider context={ctx} aria:label="OverlapRoot">
                        <SliderControl context={ctx} aria:label="OverlapCtrl">
                            <SliderTrack context={ctx}>
                                <SliderIndicator context={ctx} />
                                {thumbs}
                            </SliderTrack>
                        </SliderControl>
                    </Slider>
                    <button aria:label="ShrinkToOne" on:click={move |_| vals.set(vec![50.0])}>"Shrink"</button>
                    <button aria:label="RestoreTwo" on:click={move |_| vals.set(vec![50.0, 50.0])}>"Restore"</button>
                </view>
            }
        }
    })
    .expect("mount overlap slider");

    let ctrl_id = element(&snapshot(&rt), "OverlapCtrl").id();

    // Case A：按在重叠点 [50, 50] 左侧（x=80 -> 40），thumb_for_press 直接选中 picked=Some(0)。
    // 此时缩容卸载非活动 thumb 1 不得打断 thumb 0 的合法拖拽，data-dragging 保持一致为 true。
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Down,
        80.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        10,
    ));
    assert_eq!(
        element(&snapshot(&rt), "OverlapRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    rt.click_label("ShrinkToOne")
        .expect("shrink non-active thumb 1");
    assert!(snapshot(&rt).find_label("OverlapThumb1").is_none());
    assert_eq!(
        element(&snapshot(&rt), "OverlapRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true),
        "unmounting non-active thumb 1 while thumb 0 is already picked must keep thumb 0 drag alive"
    );
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Move,
        60.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        20,
    ));
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Up,
        60.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        30,
    ));
    assert_eq!(
        element(&snapshot(&rt), "OverlapRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );
    assert_eq!(
        element(&snapshot(&rt), "OverlapThumb0").text_value(),
        Some("30")
    );
    assert_eq!(commits.borrow().len(), 1);
    commits.borrow_mut().clear();

    // Case B：恢复 [50, 50] 并精准按在重叠点（x=100 -> 50，picked=None, pending=[0, 1]）。
    // 缩容卸载待决成员 thumb 1 取消拖拽会话，且同一 turn 内 data-dragging 立即翻回 false。
    rt.click_label("RestoreTwo").expect("restore two");
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Down,
        100.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        40,
    ));
    assert_eq!(
        element(&snapshot(&rt), "OverlapRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    rt.click_label("ShrinkToOne")
        .expect("shrink pending thumb 1");
    assert_eq!(
        element(&snapshot(&rt), "OverlapRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false),
        "unmounting a pending stacked thumb must cancel drag and clear data-dragging in the same turn"
    );
    let _ = rt.dispatch_pointer(pointer_input(
        &rt,
        PointerEventKind::Up,
        100.0,
        12.0,
        Some(hit(ctrl_id, TRACK)),
        50,
    ));
    assert!(
        commits.borrow().is_empty(),
        "cancelled pending-stack drag must emit zero commits"
    );
}

#[test]
fn slider_self_disabling_track_press_reports_zero_turn_errors() {
    let mut rt = Runtime::with_clock(FakeClock::new());
    rt.mount(|| {
        let dis = signal(false);
        let ctx = SliderContext::builder(20.0)
            .min(0.0)
            .max(100.0)
            .step(1.0)
            .disabled(dis)
            .on_value_change(SliderChange::new(move |_, d| {
                if d.reason() == ChangeReason::TrackPress {
                    dis.set(true);
                }
            }))
            .build();
        view! {
            <Slider context={ctx} aria:label="SelfDisSliderRoot">
                <SliderControl context={ctx} aria:label="SelfDisSliderCtrl">
                    <SliderTrack context={ctx}>
                        <SliderIndicator context={ctx} />
                        <SliderThumb context={ctx} index={0usize} aria:label="SelfDisSliderThumb" />
                    </SliderTrack>
                </SliderControl>
            </Slider>
        }
    })
    .expect("mount self disabling slider");

    let ctrl_id = element(&snapshot(&rt), "SelfDisSliderCtrl").id();
    let down_rep = rt
        .dispatch_pointer(pointer_input(
            &rt,
            PointerEventKind::Down,
            120.0,
            12.0,
            Some(hit(ctrl_id, TRACK)),
            10,
        ))
        .expect("pointer down");
    assert!(
        down_rep.errors().is_empty(),
        "TrackPress callback disabling slider must not emit HandlerFailed for queued thumb focus: {:?}",
        down_rep.errors()
    );
    let snap = snapshot(&rt);
    assert!(element(&snap, "SelfDisSliderThumb").disabled());
    assert_eq!(
        element(&snap, "SelfDisSliderRoot")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );

    // 2. 主指针 1 活动拖拽期间，第二指针 2 派发 Down / Move / Up / Cancel 均必须被忽略：
    //    `data-dragging` 全程保持 true，不释放主指针捕获，最终主指针 1 抬起正常提交 on_value_commit。
    let commits: Rc<RefCell<Vec<Vec<f64>>>> = Rc::new(RefCell::new(Vec::new()));
    let mut p2_rt = Runtime::with_clock(FakeClock::new());
    p2_rt
        .mount({
            let commits = Rc::clone(&commits);
            move || {
                let ctx = SliderContext::builder(20.0)
                    .min(0.0)
                    .max(100.0)
                    .step(1.0)
                    .on_value_commit(SliderCommit::new(move |vals, _| {
                        commits.borrow_mut().push(vals.to_vec());
                    }))
                    .build();
                view! {
                    <Slider context={ctx} aria:label="P2Root">
                        <SliderControl context={ctx} aria:label="P2Ctrl">
                            <SliderTrack context={ctx}>
                                <SliderIndicator context={ctx} />
                                <SliderThumb context={ctx} index={0usize} aria:label="P2Thumb" />
                            </SliderTrack>
                        </SliderControl>
                    </Slider>
                }
            }
        })
        .expect("mount p2 slider");

    let p2_ctrl = element(&snapshot(&p2_rt), "P2Ctrl").id();
    p2_rt
        .dispatch_pointer(pointer_input(
            &p2_rt,
            PointerEventKind::Down,
            120.0,
            12.0,
            Some(hit(p2_ctrl, TRACK)),
            10,
        ))
        .expect("p1 down");
    p2_rt
        .dispatch_pointer(pointer_input(
            &p2_rt,
            PointerEventKind::Move,
            160.0,
            12.0,
            Some(hit(p2_ctrl, TRACK)),
            20,
        ))
        .expect("p1 move");

    for kind in [
        PointerEventKind::Down,
        PointerEventKind::Move,
        PointerEventKind::Up,
        PointerEventKind::Cancel,
    ] {
        let mut stray = PointerInput::new(kind, 2, PointerType::Touch, Point::new(40.0, 12.0))
            .with_hit_path(Some(hit(p2_ctrl, TRACK)));
        if matches!(kind, PointerEventKind::Down | PointerEventKind::Up) {
            stray = stray.with_button(Some(MouseButton::Primary));
        }
        p2_rt.dispatch_pointer(stray).expect("stray p2 event");
        assert_eq!(
            element(&snapshot(&p2_rt), "P2Root")
                .attr("data-dragging")
                .and_then(SnapshotAttr::as_bool),
            Some(true),
            "second-pointer {kind:?} must not cancel or hijack active primary drag"
        );
    }

    p2_rt
        .dispatch_pointer(pointer_input(
            &p2_rt,
            PointerEventKind::Up,
            160.0,
            12.0,
            Some(hit(p2_ctrl, TRACK)),
            30,
        ))
        .expect("p1 up");
    assert_eq!(
        element(&snapshot(&p2_rt), "P2Root")
            .attr("data-dragging")
            .and_then(SnapshotAttr::as_bool),
        Some(false)
    );
    assert_eq!(
        *commits.borrow(),
        vec![vec![80.0]],
        "primary pointer Up after ignored second-pointer events must still commit [80.0]"
    );
}
