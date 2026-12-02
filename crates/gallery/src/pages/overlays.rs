//! 浮层页面：锚定菜单、提示与模态对话框。

use zenui::prelude::*;

/// 锚点浮层、tooltip 与模态对话框。
#[component]
pub(crate) fn OverlaysPage() -> MountResult<MountPlan> {
    let menu_trigger = element_ref();
    let help_trigger = element_ref();
    let menu_open = signal(true);
    let dialog_open = signal(true);
    let last = signal(String::from("none"));
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Overlays"</text>
            <text class="text-sm text-muted">
                "Anchored menus flip inside the viewport; the dialog is a modal focus scope."
            </text>
            <view class="flex-row gap-3 items-center">
                <button
                    ref={menu_trigger}
                    class="bg-control rounded-md px-3 py-1"
                    label="Open menu"
                    on:click={move || menu_open.set(!menu_open.get())}
                >"Open menu"</button>
                <button
                    ref={help_trigger}
                    class="bg-control rounded-md px-3 py-1"
                    label="Show help"
                >"Help"</button>
                <button
                    class="bg-control rounded-md px-3 py-1"
                    label="Open dialog"
                    on:click={move || dialog_open.set(!dialog_open.get())}
                >"Open dialog"</button>
            </view>
            <view class="flex-col gap-2 p-4 bg-control rounded-md" style:height={once(px(240.0))}>
                <text class="text-sm text-muted">"Page content stays painted under the overlay layer."</text>
                <text class="text-sm">"Use the buttons above to toggle the menu and the dialog."</text>
                <text class="text-xs text-muted">{move || format!("Last overlay action: {}", last.get())}</text>
            </view>
            <overlay
                label="Row menu overlay"
                anchor={menu_trigger}
                side="bottom"
                align="start"
                offset="6"
                open={menu_open}
            >
                <view role="menu" label="Row menu" class="flex-col gap-1 p-2 bg-surface border rounded-md shadow-md">
                    <view
                        role="menuitem"
                        label="Cut"
                        class="px-3 py-1 rounded-sm hover:bg-control"
                        on:click={move || {
                            menu_open.set(false);
                            last.set(String::from("cut"));
                        }}
                    >"Cut"</view>
                    <view
                        role="menuitem"
                        label="Copy"
                        class="px-3 py-1 rounded-sm hover:bg-control"
                        on:click={move || {
                            menu_open.set(false);
                            last.set(String::from("copy"));
                        }}
                    >"Copy"</view>
                    <view
                        role="menuitem"
                        label="Paste"
                        class="px-3 py-1 rounded-sm hover:bg-control"
                        on:click={move || {
                            menu_open.set(false);
                            last.set(String::from("paste"));
                        }}
                    >"Paste"</view>
                    <view role="separator" class="border-t" />
                    <view
                        role="menuitem"
                        label="Delete"
                        class="px-3 py-1 rounded-sm text-muted"
                        on:click={move || {
                            menu_open.set(false);
                            last.set(String::from("delete"));
                        }}
                    >"Delete"</view>
                </view>
            </overlay>
            <overlay
                label="Help tip overlay"
                anchor={help_trigger}
                side="top"
                align="center"
                offset="4"
                open={true}
            >
                <view role="tooltip" label="Help tip" class="px-2 py-1 bg-accent text-inverse rounded-sm">
                    <text class="text-xs">"Opens the help topic."</text>
                </view>
            </overlay>
            <overlay
                label="Dialog overlay"
                anchor-x="480"
                anchor-y="260"
                side="bottom"
                align="center"
                offset="8"
                open={dialog_open}
            >
                <view
                    role="dialog"
                    label="Confirm rename"
                    modal={true}
                    class="flex-col gap-3 p-4 bg-surface border rounded-lg shadow-lg"
                    style:width={once(px(320.0))}
                >
                    <text class="text-base font-semibold">"Rename this file?"</text>
                    <text class="text-sm text-muted">"The modal scope blocks focus and pointer input behind it."</text>
                    <view class="flex-row justify-between items-center">
                        <button
                            class="bg-control rounded-md px-3 py-1"
                            label="Cancel rename"
                            on:click={move || {
                                dialog_open.set(false);
                                last.set(String::from("dialog cancelled"));
                            }}
                        >"Cancel"</button>
                        <button
                            class="bg-accent text-inverse rounded-md px-3 py-1"
                            label="Confirm rename action"
                            on:click={move || {
                                dialog_open.set(false);
                                last.set(String::from("dialog confirmed"));
                            }}
                        >"Rename"</button>
                    </view>
                </view>
            </overlay>
        </view>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlay_open(runtime: &Runtime, label: &str) -> Option<bool> {
        runtime
            .presentation()
            .ok()?
            .elements()
            .find(|element| element.tag() == "overlay" && element.label() == Some(label))
            .and_then(|element| element.attr("open"))
            .and_then(|attr| attr.as_bool())
    }

    #[test]
    fn the_dialog_buttons_close_the_modal_overlay() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        assert_eq!(overlay_open(&runtime, "Dialog overlay"), Some(true));
        let report = runtime
            .click_label("Cancel rename")
            .expect("dismiss the dialog");
        assert!(report.is_ok(), "{:?}", report.errors());
        let texts = runtime.texts();
        assert!(
            texts.iter().any(|text| text.contains("dialog cancelled")),
            "handler did not run: {texts:?}"
        );
        assert_eq!(
            overlay_open(&runtime, "Dialog overlay"),
            Some(false),
            "the dialog's own button closes the overlay"
        );
    }

    #[test]
    fn the_modal_dialog_makes_the_menu_inert_until_it_closes() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        let error = runtime
            .click_label("Copy")
            .expect_err("the modal dialog must block the menu");
        assert!(
            matches!(&error, MountError::Component(message) if message.contains("inert")),
            "unexpected error: {error:?}"
        );

        runtime
            .click_label("Cancel rename")
            .expect("close the modal dialog");
        let report = runtime
            .click_label("Copy")
            .expect("activate a menu item after the dialog closes");
        assert!(report.is_ok(), "{:?}", report.errors());
        let texts = runtime.texts();
        assert!(
            texts.iter().any(|text| text.contains("copy")),
            "handler did not run: {texts:?}"
        );
        assert_eq!(
            overlay_open(&runtime, "Row menu overlay"),
            Some(false),
            "the menu item closes the menu"
        );
        assert_eq!(
            overlay_open(&runtime, "Help tip overlay"),
            Some(true),
            "an unanchored tooltip stays open"
        );
    }
}
