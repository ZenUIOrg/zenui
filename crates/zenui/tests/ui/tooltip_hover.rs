//! Tooltip 与 HoverCard 的公共规范路径测试。
//!
//! 组件实现留在内部 `zenui-ui` crate；本 harness 只经 facade 的 `zenui::ui`
//! 与默认宏根验证可挂载、延迟打开、焦点不夺取与禁用门。

#![allow(unused_braces)]

use std::time::Duration;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::ui::{HoverCard, Tooltip, TooltipController, TooltipOptions};

fn trigger(text: &'static str) -> impl Fn() -> MountResult<MountPlan> + 'static {
    move || {
        view! {
            <text>{text}</text>
        }
    }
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

#[test]
fn a_tooltip_opens_after_its_delay_and_escape_closes_it_through_the_public_path() {
    let clock = FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount(move || {
            let controller = TooltipController::new(TooltipOptions::default())?;
            view! {
                <view>
                    <Tooltip
                        label="Saves the file"
                        trigger_label="Save"
                        controller={controller}
                        trigger={trigger("Save")}
                    >
                        <text>"Saves the file"</text>
                    </Tooltip>
                </view>
            }
        })
        .expect("mount tooltip");

    assert_eq!(overlay_open(&runtime), Some(false));
    let trigger = runtime
        .presentation()
        .expect("snapshot")
        .find_label("Save")
        .expect("trigger")
        .id();
    runtime.focus_node(trigger).expect("focus the trigger");
    clock.advance(Duration::from_millis(499));
    runtime.dispatch_tick().expect("tick before the delay");
    assert_eq!(overlay_open(&runtime), Some(false));

    clock.advance(Duration::from_millis(1));
    runtime.dispatch_tick().expect("tick at the delay");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.as_deref()),
        Some("Save"),
        "a tooltip never takes focus"
    );

    runtime.keydown_node(trigger, Key::Escape).expect("escape");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn a_hover_card_uses_the_interactive_preset_through_the_public_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = TooltipController::new(TooltipOptions::hover_card())?;
            view! {
                <view>
                    <HoverCard
                        label="Account details"
                        trigger_label="Account"
                        controller={controller}
                        trigger={trigger("Account")}
                    >
                        <button aria:label="Open settings">"Open settings"</button>
                    </HoverCard>
                </view>
            }
        })
        .expect("mount hover card");
    let snapshot = runtime.presentation().expect("snapshot");
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the anchored root");
    assert_eq!(
        overlay.attr("side").and_then(SnapshotAttr::as_text),
        Some("top")
    );
    assert_eq!(
        overlay.attr("collision").and_then(SnapshotAttr::as_text),
        Some("flip"),
        "the default arrow keeps flip collision and follows data-side"
    );
    assert!(
        snapshot.elements().any(|element| {
            element.tag() == "icon"
                && element.attr("glyph").and_then(SnapshotAttr::as_icon)
                    == Some(zenui::icons::CHEVRON_DOWN)
        }),
        "the hover card paints its arrow through the public path"
    );
}

#[test]
fn a_disabled_tooltip_never_opens_through_the_public_path() {
    let clock = FakeClock::new();
    let mut runtime = Runtime::with_clock(clock.clone());
    runtime
        .mount(move || {
            let controller = TooltipController::new(TooltipOptions::default().disabled(true))?;
            view! {
                <view>
                    <Tooltip
                        label="Saves the file"
                        trigger_label="Save"
                        controller={controller}
                        trigger={trigger("Save")}
                    >
                        <text>"Saves the file"</text>
                    </Tooltip>
                </view>
            }
        })
        .expect("mount disabled tooltip");
    let snapshot = runtime.presentation().expect("snapshot");
    let trigger = snapshot.find_label("Save").expect("trigger");
    assert!(trigger.disabled());
    let trigger = trigger.id();
    let _ = runtime.focus_node(trigger);
    clock.advance(Duration::from_millis(1_000));
    runtime.dispatch_tick().expect("tick");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn the_hover_card_component_rejects_a_plain_tooltip_controller() {
    let mut runtime = Runtime::new();
    let mounted = runtime.mount(move || {
        let controller = TooltipController::new(TooltipOptions::default())?;
        view! {
            <view>
                <HoverCard
                    label="Account details"
                    trigger_label="Account"
                    controller={controller}
                    trigger={trigger("Account")}
                >
                    <text>"Account details"</text>
                </HoverCard>
            </view>
        }
    });
    assert!(
        mounted.is_err(),
        "HoverCard requires the interactive preset"
    );
}
