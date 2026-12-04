//! Popover、Popconfirm 与 Toast 的公共规范路径测试。
//!
//! 组件实现留在内部 crate；本 harness 只经 facade 的 `zenui::ui` 与默认宏根
//! 验证组件可挂载、可交互，避免内部路径泄漏到应用侧。

#![allow(unused_braces)]

use std::cell::RefCell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::ui::{
    Button, ButtonOptions, Popover, PopoverController, PopoverOptions, ToastHost, ToastOptions,
    ToastQueue, ToastRequest,
};

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
}

#[test]
fn a_popover_mounts_and_opens_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = PopoverController::new(PopoverOptions::default())?;
            view! {
                <view>
                    <Popover
                        label="Settings"
                        trigger_label="Open settings"
                        controller={controller}
                        trigger={trigger("Open")}
                    >
                        <text>"Body"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount popover");
    runtime.click_label("Open settings").expect("open");
    let snapshot = runtime.presentation().expect("snapshot");
    let open = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool);
    assert_eq!(open, Some(true));
    assert!(runtime.texts().contains(&String::from("Body")));
}

#[test]
fn toasts_mount_and_push_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            let push = queue.clone();
            let host = queue.clone();
            view! {
                <view>
                    <button aria:label="Push" on:click={move |_| {
                        push.push(ToastRequest::new("Saved"));
                    }}>"Push"</button>
                    <ToastHost controller={host} />
                </view>
            }
        })
        .expect("mount toast host");
    runtime.click_label("Push").expect("push");
    assert!(runtime.texts().contains(&String::from("Saved")));
}

#[test]
fn a_toast_pushed_by_keyboard_activation_expires_on_the_injected_clock() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            let push = queue.clone();
            let host = queue.clone();
            view! {
                <view>
                    <Button
                        label="Push"
                        on_click={move || {
                            push.push(ToastRequest::new("Keyed"));
                        }}
                        options={ButtonOptions::default()}
                    />
                    <ToastHost controller={host} />
                </view>
            }
        })
        .expect("mount toast host");
    let button = runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "button" && element.label() == Some("Push"))
        .expect("the push button")
        .id();
    runtime.focus_node(button).expect("focus the button");
    runtime
        .keydown_node(button, Key::Enter)
        .expect("activate the button");
    assert!(runtime.texts().contains(&String::from("Keyed")));

    let clock = runtime.fake_clock().expect("headless fake clock");
    clock.set(std::time::Duration::from_secs(5));
    runtime.dispatch_tick().expect("tick at the deadline");
    assert!(
        !runtime.texts().contains(&String::from("Keyed")),
        "a keyboard-pushed toast uses the same injected clock"
    );
}

#[test]
fn a_toast_pushed_by_a_delayed_task_starts_its_timer_at_delivery() {
    let slot: Rc<RefCell<Option<ToastQueue>>> = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let queue = ToastQueue::new(ToastOptions::default())?;
            *capture.borrow_mut() = Some(queue.clone());
            let host = queue;
            view! {
                <view>
                    <ToastHost controller={host} />
                </view>
            }
        })
        .expect("mount toast host");
    let queue = slot.borrow().clone().expect("the queue was created");
    let clock = runtime.fake_clock().expect("headless fake clock");

    let scope = runtime.task_scope();
    let task = runtime
        .spawn_task_after(scope, std::time::Duration::from_secs(1), |_| ())
        .expect("spawn the delayed push");
    runtime
        .task_done(task, move |_| {
            queue.push(ToastRequest::new("Later"));
            Ok(())
        })
        .expect("register the continuation");

    clock.set(std::time::Duration::from_secs(1));
    runtime.dispatch_tick().expect("start the delayed task");
    runtime.settle_tasks().expect("deliver the push");
    assert!(runtime.texts().contains(&String::from("Later")));

    // 交付发生在 1s 读数；默认 5s 到期在 6s，而不是从登记时的 5s。
    clock.set(std::time::Duration::from_secs(5));
    runtime
        .dispatch_tick()
        .expect("tick before the toast deadline");
    assert!(runtime.texts().contains(&String::from("Later")));
    clock.set(std::time::Duration::from_secs(6));
    runtime.dispatch_tick().expect("tick at the toast deadline");
    assert!(
        !runtime.texts().contains(&String::from("Later")),
        "the toast timer starts at delivery, using the delivery turn's reading"
    );
}

#[test]
fn a_controller_can_be_created_and_cloned_before_mount() {
    let slot = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&slot);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = PopoverController::new(PopoverOptions::default())?;
            *capture.borrow_mut() = Some(controller.clone());
            let trigger_controller = controller.clone();
            view! {
                <view>
                    <button
                        aria:label="Programmatic"
                        on:click={move |_| trigger_controller.open()}
                    >
                        "Programmatic"
                    </button>
                    <Popover
                        label="Panel"
                        trigger_label="Trigger"
                        controller={controller}
                        trigger={trigger("Trigger")}
                    >
                        <text>"Panel"</text>
                    </Popover>
                </view>
            }
        })
        .expect("mount");
    let controller = slot.borrow().clone().expect("controller");
    runtime.click_label("Programmatic").expect("open");
    assert!(controller.is_open());
}
