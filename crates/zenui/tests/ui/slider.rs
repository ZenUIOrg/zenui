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
