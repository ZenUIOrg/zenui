//! 面板页面：模态 Sheet 与非模态 Drawer 的边缘锚定。

use zenui::prelude::*;
use zenui::ui::{Drawer, Sheet, SheetController, SheetOpen, SheetOptions, SheetSide};

/// 边缘面板：右侧模态 Sheet 高于左侧非模态 Drawer。
#[component]
pub(crate) fn PanelsPage() -> MountResult<MountPlan> {
    let sheet = SheetController::new(
        SheetOptions::default()
            .open(SheetOpen::Uncontrolled(true))
            .side(SheetSide::End)
            .size(Length::em(22.0)),
    )?;
    let drawer = SheetController::new(
        SheetOptions::drawer()
            .open(SheetOpen::Uncontrolled(true))
            .side(SheetSide::Start)
            .size(Length::px(220.0)),
    )?;
    let open_sheet = sheet.clone();
    let cancel_sheet = sheet.clone();
    let apply_sheet = sheet.clone();
    let close_drawer = drawer.clone();
    let inbox_close = drawer.clone();
    let last = signal(String::from("none"));
    let last_sheet = last;
    let last_apply = last;
    let last_drawer = last;
    let last_inbox = last;
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Panels"</text>
            <text class="text-sm text-muted">
                "The modal sheet slides in from the inline end; the non-modal drawer stays on the inline start and leaves the page interactive."
            </text>
            <view class="flex-row gap-3 items-center">
                <button
                    class="bg-control rounded-md px-3 py-1"
                    label="Open sheet"
                    on:click={move || open_sheet.open()}
                >"Open sheet"</button>
                <text class="text-sm">"The drawer closes only itself; the sheet is a modal scope."</text>
            </view>
            <view class="flex-col gap-2 p-4 bg-control rounded-md" style:height={once(px(240.0))}>
                <text class="text-sm text-muted">"Page content stays behind the overlay layer."</text>
                <text class="text-xs text-muted">{move || format!("Last panel action: {}", last.get())}</text>
            </view>
            <Drawer
                title="Navigation"
                description="The page stays interactive beside the drawer."
                controller={drawer}
            >
                <view class="flex-col gap-2">
                    <button
                        class="bg-control rounded-md px-3 py-1"
                        label="Inbox"
                        on:click={move || {
                            inbox_close.close();
                            last_inbox.set(String::from("inbox"));
                        }}
                    >"Inbox"</button>
                    <button
                        class="bg-control rounded-md px-3 py-1"
                        label="Close drawer"
                        on:click={move || {
                            close_drawer.close();
                            last_drawer.set(String::from("drawer closed"));
                        }}
                    >"Close drawer"</button>
                </view>
            </Drawer>
            <Sheet
                title="Filters"
                description="The modal sheet traps focus and blocks the page behind it."
                controller={sheet}
            >
                <text class="text-sm text-muted">
                    "Edge anchoring follows the inline direction; the slide is renderer-owned."
                </text>
                <view class="flex-row justify-between items-center gap-2">
                    <button
                        class="bg-control rounded-md px-3 py-1"
                        label="Cancel filters"
                        on:click={move || {
                            cancel_sheet.close();
                            last_sheet.set(String::from("filters cancelled"));
                        }}
                    >"Cancel"</button>
                    <button
                        class="bg-accent text-inverse rounded-md px-3 py-1"
                        label="Apply filters"
                        on:click={move || {
                            apply_sheet.close();
                            last_apply.set(String::from("filters applied"));
                        }}
                    >"Apply"</button>
                </view>
            </Sheet>
        </view>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay_states(runtime: &Runtime) -> Vec<bool> {
        runtime
            .presentation()
            .expect("snapshot")
            .elements()
            .filter(|element| element.tag() == "overlay")
            .filter_map(|element| element.attr("open").and_then(|attr| attr.as_bool()))
            .collect()
    }

    #[test]
    fn the_sheet_and_drawer_start_open_and_close_independently() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <PanelsPage /> })
            .expect("mount panels");
        assert_eq!(overlay_states(&runtime), vec![true, true]);

        runtime
            .click_label("Cancel filters")
            .expect("cancel the sheet");
        assert_eq!(overlay_states(&runtime), vec![true, false]);
        let texts = runtime.texts();
        assert!(texts.iter().any(|text| text.contains("filters cancelled")));

        // 非模态抽屉在 sheet 关闭后仍可交互。
        runtime.click_label("Inbox").expect("activate the drawer");
        assert_eq!(overlay_states(&runtime), vec![false, false]);
        let texts = runtime.texts();
        assert!(texts.iter().any(|text| text.contains("inbox")));
    }

    #[test]
    fn the_modal_sheet_blocks_the_drawer_while_it_is_open() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <PanelsPage /> })
            .expect("mount panels");
        let error = runtime
            .click_label("Inbox")
            .expect_err("the modal sheet blocks the drawer");
        assert!(
            format!("{error}").contains("inert"),
            "unexpected error: {error}"
        );
    }
}
