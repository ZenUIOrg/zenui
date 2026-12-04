//! Sheet 与 Drawer 的公共规范路径测试。
//!
//! 组件实现留在内部 crate；本 harness 只经 facade 的 `zenui::ui` 与默认宏根
//! 验证组件可挂载、可打开、可关闭，避免内部路径泄漏到应用侧。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::SnapshotAttr;
use zenui::ui::{Drawer, Sheet, SheetController, SheetOptions, SheetSide};

fn overlay_open(runtime: &Runtime) -> Option<bool> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .and_then(|element| element.attr("open"))
        .and_then(SnapshotAttr::as_bool)
}

fn panel_attr(runtime: &Runtime, name: &str) -> Option<String> {
    runtime
        .presentation()
        .expect("snapshot")
        .elements()
        .find(|element| element.attr("slide-from").is_some())
        .and_then(|element| element.attr(name))
        .and_then(SnapshotAttr::as_text)
        .map(str::to_owned)
}

#[test]
fn a_sheet_mounts_and_opens_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = SheetController::new(
                SheetOptions::default()
                    .side(SheetSide::End)
                    .size(Length::em(20.0)),
            )?;
            let open = controller.clone();
            let close = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <Sheet
                        title="Filters"
                        description="The public path mounts the modal edge panel."
                        controller={controller}
                    >
                        <button aria:label="Close" on:click={move || close.close()}>"Close"</button>
                    </Sheet>
                </view>
            }
        })
        .expect("mount sheet");
    assert_eq!(overlay_open(&runtime), Some(false));
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));
    assert!(
        runtime
            .texts()
            .iter()
            .any(|text| text == "The public path mounts the modal edge panel.")
    );
    assert_eq!(panel_attr(&runtime, "slide-from").as_deref(), Some("end"));
    runtime.click_label("Close").expect("close");
    assert_eq!(overlay_open(&runtime), Some(false));
}

#[test]
fn a_drawer_opens_non_modally_through_the_public_component_path() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let controller = SheetController::new(
                SheetOptions::drawer()
                    .side(SheetSide::Start)
                    .size(Length::px(240.0)),
            )?;
            let open = controller.clone();
            view! {
                <view>
                    <button aria:label="Open" on:click={move || open.open()}>"Open"</button>
                    <Drawer
                        title="Navigation"
                        description=""
                        controller={controller}
                    >
                        <text>"Links"</text>
                    </Drawer>
                </view>
            }
        })
        .expect("mount drawer");
    runtime.click_label("Open").expect("open");
    assert_eq!(overlay_open(&runtime), Some(true));
    let snapshot = runtime.presentation().expect("snapshot");
    let frame = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the drawer frame");
    assert_eq!(
        frame
            .attr("hit-transparent")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let panel = snapshot
        .elements()
        .find(|element| element.attr("slide-from").is_some())
        .expect("the drawer panel");
    assert_eq!(
        panel.attr("slide-from").and_then(SnapshotAttr::as_text),
        Some("start")
    );
}
