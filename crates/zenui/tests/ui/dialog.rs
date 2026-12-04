//! Dialog 与 AlertDialog 的公共规范路径测试。
//!
//! 组件实现留在内部 crate；本 harness 只经 facade 的 `zenui::ui` 与默认宏根
//! 验证组件可挂载、可打开、可确认，避免内部路径泄漏到应用侧。

#![allow(unused_braces)]

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::ui::{AlertDialog, AlertDialogOptions, Dialog, DialogController, DialogOptions};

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
fn a_dialog_mounts_and_opens_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = DialogController::new(DialogOptions::default())?;
            let open = controller.clone();
            let close = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <Dialog
                        title="Rename this file?"
                        description="The public path mounts the modal frame."
                        controller={controller}
                    >
                        <button aria:label="Close" on:click={move || close.close()}>"Close"</button>
                    </Dialog>
                </view>
            }
        })
        .expect("mount dialog");
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert!(
        runtime
            .texts()
            .iter()
            .any(|text| text == "The public path mounts the modal frame.")
    );
    runtime.click_label("Close").expect("close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn an_alert_dialog_confirms_through_the_public_component_path() {
    let confirms = Rc::new(Cell::new(0));
    let count = Rc::clone(&confirms);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = DialogController::new(DialogOptions::default())?;
            let open = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <AlertDialog
                        title="Delete this file?"
                        message="This cannot be undone."
                        on_confirm={move || count.set(count.get() + 1)}
                        controller={controller}
                        options={AlertDialogOptions::default().danger(true)}
                    />
                </view>
            }
        })
        .expect("mount alert");
    runtime.click_label("Open").expect("open");
    runtime.click_label("Confirm").expect("confirm");
    assert_eq!(confirms.get(), 1);
    assert_eq!(overlay_open(&runtime), Some(false));
}
