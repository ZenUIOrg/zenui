//! toast 队列控制器与宿主的单元测试。

#![allow(unused_braces)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use zenui_behavior::kernel::ChangeReason;
use zenui_behavior::toast::{ToastId, ToastPriority};
use zenui_macro::view;
use zenui_presentation::SnapshotAttr;
use zenui_runtime::{FakeClock, Runtime};
use zenui_style::vocabulary::Role;

use super::*;

type IdLog = Rc<RefCell<Vec<Option<ToastId>>>>;

struct Fixture {
    runtime: Runtime,
    queue: ToastQueue,
    clock: FakeClock,
    pushed: IdLog,
}

fn push_button(
    queue: &ToastQueue,
    pushed: &IdLog,
    request: ToastRequest,
) -> Box<dyn Fn() + 'static> {
    let queue = queue.clone();
    let pushed = Rc::clone(pushed);
    Box::new(move || {
        if let Some(id) = queue.push(request.clone()) {
            pushed.borrow_mut().push(Some(id));
        }
    })
}

fn mount(max_visible: usize, placement: ToastPlacement) -> Fixture {
    let pushed: IdLog = Rc::new(RefCell::new(Vec::new()));
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let fixture_pushed = Rc::clone(&pushed);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::new(max_visible, placement))?;
            *capture.borrow_mut() = Some(queue.clone());
            let hover_in = queue.clone();
            let hover_out = queue.clone();
            let close = queue.clone();
            let push = |request: ToastRequest| push_button(&queue, &fixture_pushed, request);
            let saved = push(ToastRequest::new("Saved"));
            let updated = push(
                ToastRequest::new("Updated")
                    .dedupe("save")
                    .timeout(Duration::from_secs(5)),
            );
            let keyed = push(
                ToastRequest::new("Saved")
                    .dedupe("save")
                    .timeout(Duration::from_secs(5)),
            );
            let low = push(ToastRequest::new("Low").priority(ToastPriority::Low));
            let normal = push(ToastRequest::new("Normal").priority(ToastPriority::Normal));
            let high = push(ToastRequest::new("High").priority(ToastPriority::High));
            let danger = push(ToastRequest::new("Danger").variant(ToastVariant::Danger));
            let action_result = Rc::new(Cell::new(0));
            let action_count = Rc::clone(&action_result);
            let action = push(ToastRequest::new("Action").action(ToastAction::new(
                "Undo",
                move || {
                    action_count.set(action_count.get() + 1);
                },
            )));
            let _ = (
                &saved, &updated, &keyed, &low, &normal, &high, &danger, &action,
            );
            view! {
                root = ::zenui_runtime;
                <view>
                    <button aria:label="Push saved" on:click={move |_| saved()}>"S"</button>
                    <button aria:label="Push updated" on:click={move |_| updated()}>"U"</button>
                    <button aria:label="Push keyed" on:click={move |_| keyed()}>"K"</button>
                    <button aria:label="Push low" on:click={move |_| low()}>"L"</button>
                    <button aria:label="Push normal" on:click={move |_| normal()}>"N"</button>
                    <button aria:label="Push high" on:click={move |_| high()}>"H"</button>
                    <button aria:label="Push danger" on:click={move |_| danger()}>"D"</button>
                    <button aria:label="Push action" on:click={move |_| action()}>"A"</button>
                    <button
                        aria:label="Hover in"
                        on:click={move |_| {
                            if let Some(id) = hover_in.visible().first().copied() {
                                hover_in.hover(id, true);
                            }
                        }}
                    >
                        "In"
                    </button>
                    <button
                        aria:label="Hover out"
                        on:click={move |_| {
                            if let Some(id) = hover_out.visible().first().copied() {
                                hover_out.hover(id, false);
                            }
                        }}
                    >
                        "Out"
                    </button>
                    <button
                        aria:label="Close first"
                        on:click={move |_| {
                            if let Some(id) = close.visible().first().copied() {
                                close.dismiss(id);
                            }
                        }}
                    >
                        "C"
                    </button>
                    <ToastHost controller={queue} />
                </view>
            }
        })
        .expect("mount toast host");
    let queue = slot.borrow().clone().expect("queue");
    let clock = runtime.fake_clock().expect("fake runtime clock");
    Fixture {
        runtime,
        queue,
        clock,
        pushed,
    }
}

fn texts(runtime: &Runtime) -> Vec<String> {
    runtime.texts()
}

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn tick(fixture: &mut Fixture, millis: u64) {
    // 到期由 runtime tick 结算；测试只推进注入时钟，不再调用组件 advance。
    fixture.clock.set(Duration::from_millis(millis));
    fixture.runtime.dispatch_tick().expect("tick");
}

#[test]
fn options_clamp_the_visible_lanes() {
    assert_eq!(
        ToastOptions::new(0, ToastPlacement::TopLeft).max_visible(),
        1
    );
    assert_eq!(
        ToastOptions::new(99, ToastPlacement::TopLeft).max_visible(),
        8
    );
    assert_eq!(ToastOptions::default().max_visible(), 5);
    assert_eq!(
        ToastOptions::default().placement_value(),
        ToastPlacement::BottomRight
    );
}

#[test]
fn placements_map_to_the_window_corners() {
    use zenui_style::vocabulary::{PlacementAlign, PlacementSide};
    for (placement, side, align) in [
        (
            ToastPlacement::TopLeft,
            PlacementSide::Bottom,
            PlacementAlign::Start,
        ),
        (
            ToastPlacement::TopRight,
            PlacementSide::Bottom,
            PlacementAlign::End,
        ),
        (
            ToastPlacement::BottomLeft,
            PlacementSide::Top,
            PlacementAlign::Start,
        ),
        (
            ToastPlacement::BottomRight,
            PlacementSide::Top,
            PlacementAlign::End,
        ),
    ] {
        assert_eq!(placement.side(), side);
        assert_eq!(placement.align(zenui_style::Direction::Ltr), align);
    }

    // 角位是物理方向：RTL 下逻辑 start/end 交换，命名角位不变。
    assert_eq!(
        ToastPlacement::BottomRight.align(zenui_style::Direction::Rtl),
        PlacementAlign::Start
    );
    assert_eq!(
        ToastPlacement::TopLeft.align(zenui_style::Direction::Rtl),
        PlacementAlign::End
    );
}

#[test]
fn a_toast_queue_creates_its_lanes_at_mount() {
    let fixture = mount(5, ToastPlacement::BottomRight);
    assert!(fixture.queue.is_empty());
    assert_eq!(fixture.queue.slots().len(), 5);
}

#[test]
fn pushing_a_toast_publishes_text_and_opens_the_overlay() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push saved").expect("push");
    assert!(texts(&fixture.runtime).contains(&String::from("Saved")));
    assert_eq!(overlay_open(&fixture.runtime), Some(true));
    assert_eq!(fixture.queue.len(), 1);
}

#[test]
fn a_timeout_closes_the_toast_at_the_injected_deadline() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push saved").expect("push");
    tick(&mut fixture, 4_999);
    assert!(texts(&fixture.runtime).contains(&String::from("Saved")));
    tick(&mut fixture, 5_000);
    assert!(!texts(&fixture.runtime).contains(&String::from("Saved")));
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
    let closed = fixture.queue.take_closed();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].reason(), ChangeReason::Timeout);
}

#[test]
fn hover_pauses_the_remaining_time_and_resumes_after_leave() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push saved").expect("push");
    tick(&mut fixture, 3_000);
    fixture.runtime.click_label("Hover in").expect("hover");
    tick(&mut fixture, 13_000);
    assert!(
        texts(&fixture.runtime).contains(&String::from("Saved")),
        "a paused toast does not expire"
    );
    fixture.runtime.click_label("Hover out").expect("leave");
    tick(&mut fixture, 14_999);
    assert!(texts(&fixture.runtime).contains(&String::from("Saved")));
    tick(&mut fixture, 15_000);
    assert!(!texts(&fixture.runtime).contains(&String::from("Saved")));
}

#[test]
fn a_dedupe_replace_updates_the_text_without_a_second_toast() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push keyed").expect("first");
    fixture
        .runtime
        .click_label("Push updated")
        .expect("replace");
    assert_eq!(fixture.queue.len(), 1, "the second push replaced the first");
    let presenting = texts(&fixture.runtime);
    assert!(presenting.contains(&String::from("Updated")));
    assert!(!presenting.contains(&String::from("Saved")));
}

#[test]
fn a_stronger_toast_evicts_the_weakest_visible_one() {
    let mut fixture = mount(2, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push low").expect("low");
    fixture.runtime.click_label("Push normal").expect("normal");
    fixture.runtime.click_label("Push high").expect("high");
    let pushed = fixture.pushed.borrow();
    let low_id = pushed[0].expect("the first toast id");
    assert!(
        !fixture.queue.is_visible(low_id),
        "the weakest toast was evicted"
    );
    let presenting = texts(&fixture.runtime);
    assert!(presenting.contains(&String::from("Normal")));
    assert!(presenting.contains(&String::from("High")));
    assert!(!presenting.contains(&String::from("Low")));
    let closed = fixture.queue.take_closed();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].reason(), ChangeReason::Overflow);
}

#[test]
fn a_closed_toast_ignores_its_stale_timer() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push saved").expect("push");
    fixture.runtime.click_label("Close first").expect("close");
    let closed = fixture.queue.take_closed();
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0].reason(), ChangeReason::Imperative);
    tick(&mut fixture, 20_000);
    assert!(fixture.queue.take_closed().is_empty());
    assert!(fixture.queue.is_empty());
}

#[test]
fn a_close_press_and_a_programmatic_dismiss_report_different_reasons() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push saved").expect("push");
    // 内置关闭按钮就是 Close 部件：按下它关闭，原因不是程序化调用。
    fixture
        .runtime
        .click_label("Dismiss notification")
        .expect("close press");
    assert_eq!(
        fixture
            .queue
            .take_closed()
            .iter()
            .map(|closed| closed.reason())
            .collect::<Vec<_>>(),
        [ChangeReason::ClosePress]
    );

    fixture.runtime.click_label("Push normal").expect("push");
    fixture
        .runtime
        .click_label("Close first")
        .expect("programmatic dismiss");
    assert_eq!(
        fixture
            .queue
            .take_closed()
            .iter()
            .map(|closed| closed.reason())
            .collect::<Vec<_>>(),
        [ChangeReason::Imperative]
    );
}

#[test]
fn danger_notifications_publish_the_assertive_live_region_role() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push danger").expect("push");
    let presenting = fixture.runtime.presentation().expect("snapshot");
    let alerts: Vec<_> = presenting
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Alert))
        .collect();
    assert_eq!(alerts.len(), 1);
    assert!(texts(&fixture.runtime).contains(&String::from("Danger")));
}

#[test]
fn a_toast_action_runs_once_and_keeps_the_toast_visible() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push action").expect("push");
    assert_eq!(fixture.queue.len(), 1);
    let action = fixture
        .runtime
        .presentation()
        .expect("snapshot")
        .find_label("Undo")
        .expect("action button")
        .id();
    fixture
        .runtime
        .dispatch_intent(zenui_runtime::Intent::click(action))
        .expect("action");
    assert_eq!(fixture.queue.len(), 1, "actions do not auto-dismiss");
}

#[test]
fn the_close_button_dismisses_the_toast() {
    let mut fixture = mount(3, ToastPlacement::BottomRight);
    fixture.runtime.click_label("Push saved").expect("push");
    fixture
        .runtime
        .click_label("Dismiss notification")
        .expect("close");
    assert!(fixture.queue.is_empty());
    assert_eq!(overlay_open(&fixture.runtime), Some(false));
}

#[test]
fn toast_overlay_declares_persistent_layer_for_modal_exemption() {
    let fixture = mount(3, ToastPlacement::BottomRight);
    let snapshot = fixture.runtime.presentation().expect("snapshot");
    let overlay = snapshot
        .elements()
        .find(|el| el.tag() == "overlay")
        .expect("toast overlay");
    assert_eq!(
        overlay.attr("persistent").and_then(SnapshotAttr::as_bool),
        Some(true),
        "ToastHost overlay must declare persistent=true so it stays interactive over modal dialogs"
    );
}
