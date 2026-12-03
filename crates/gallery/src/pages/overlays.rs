//! 浮层页面：锚定菜单、提示、模态对话框与确认对话框。

use zenui::prelude::*;
use zenui::ui::{
    AlertDialog, AlertDialogOptions, Dialog, DialogController, DialogOpen, DialogOptions,
};

/// 锚点浮层、tooltip、模态 Dialog 与嵌套的 AlertDialog。
#[component]
pub(crate) fn OverlaysPage() -> MountResult<MountPlan> {
    let menu_trigger = element_ref();
    let help_trigger = element_ref();
    let menu_open = signal(true);
    let last = signal(String::from("none"));
    let dialog =
        DialogController::new(DialogOptions::default().open(DialogOpen::Uncontrolled(true)))?;
    let open_dialog = dialog.clone();
    let cancel_dialog = dialog.clone();
    let rename_dialog = dialog.clone();
    let alert = DialogController::new(DialogOptions::default())?;
    let open_alert = alert.clone();
    let last_rename = last;
    let last_delete = last;
    let last_confirm = last;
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
                    on:click={move || open_dialog.open()}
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
                            last_delete.set(String::from("cut"));
                        }}
                    >"Cut"</view>
                    <view
                        role="menuitem"
                        label="Copy"
                        class="px-3 py-1 rounded-sm hover:bg-control"
                        on:click={move || {
                            menu_open.set(false);
                            last_delete.set(String::from("copy"));
                        }}
                    >"Copy"</view>
                    <view
                        role="menuitem"
                        label="Paste"
                        class="px-3 py-1 rounded-sm hover:bg-control"
                        on:click={move || {
                            menu_open.set(false);
                            last_delete.set(String::from("paste"));
                        }}
                    >"Paste"</view>
                    <view role="separator" class="border-t" />
                    <view
                        role="menuitem"
                        label="Delete"
                        class="px-3 py-1 rounded-sm text-muted"
                        on:click={move || {
                            menu_open.set(false);
                            last_delete.set(String::from("delete"));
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
            <Dialog
                title="Rename this file?"
                description="The modal scope blocks focus and pointer input behind it."
                controller={dialog}
            >
                <text class="text-sm text-muted">
                    "Choose an action; the dialog traps focus until it closes."
                </text>
                <view class="flex-row justify-between items-center gap-2">
                    <button
                        class="bg-control rounded-md px-3 py-1"
                        label="Cancel rename"
                        on:click={move || {
                            cancel_dialog.close();
                            last_rename.set(String::from("dialog cancelled"));
                        }}
                    >"Cancel"</button>
                    <view class="flex-row gap-2">
                        <button
                            class="bg-control rounded-md px-3 py-1"
                            label="Delete file"
                            on:click={move || open_alert.open()}
                        >"Delete…"</button>
                        <button
                            class="bg-accent text-inverse rounded-md px-3 py-1"
                            label="Rename file"
                            on:click={move || {
                                rename_dialog.close();
                                last_rename.set(String::from("renamed"));
                            }}
                        >"Rename"</button>
                    </view>
                </view>
            </Dialog>
            <AlertDialog
                title="Delete this file?"
                message="This action cannot be undone."
                on_confirm={move || last_confirm.set(String::from("file deleted"))}
                controller={alert}
                options={AlertDialogOptions::default()
                    .danger(true)
                    .confirm_label("Delete permanently")
                    .cancel_label("Keep file")}
            />
        </view>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui::style::vocabulary::Role;

    fn overlay_open(runtime: &Runtime, role: Role) -> Option<bool> {
        runtime
            .presentation()
            .ok()?
            .elements()
            .find(|element| element.tag() == "overlay" && element.semantics().role() == Some(role))
            .and_then(|element| element.attr("open"))
            .and_then(|attr| attr.as_bool())
    }

    #[test]
    fn the_dialog_starts_open_and_closes_from_its_own_action() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        assert_eq!(overlay_open(&runtime, Role::Dialog), Some(true));
        let error = runtime
            .click_label("Copy")
            .expect_err("the modal dialog blocks the menu");
        assert!(
            format!("{error}").contains("inert"),
            "unexpected error: {error}"
        );

        let report = runtime
            .click_label("Cancel rename")
            .expect("cancel the dialog");
        assert!(report.is_ok(), "{:?}", report.errors());
        assert_eq!(overlay_open(&runtime, Role::Dialog), Some(false));
        let texts = runtime.texts();
        assert!(texts.iter().any(|text| text.contains("dialog cancelled")));

        let report = runtime.click_label("Copy").expect("activate a menu item");
        assert!(report.is_ok(), "{:?}", report.errors());
    }

    #[test]
    fn the_alert_dialog_stacks_over_the_dialog_and_keeps_it_open() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        runtime.click_label("Delete file").expect("open the alert");
        assert_eq!(overlay_open(&runtime, Role::Dialog), Some(true));
        assert_eq!(overlay_open(&runtime, Role::AlertDialog), Some(true));

        runtime.click_label("Keep file").expect("cancel the alert");
        assert_eq!(
            overlay_open(&runtime, Role::AlertDialog),
            Some(false),
            "cancel closes only the alert"
        );
        assert_eq!(
            overlay_open(&runtime, Role::Dialog),
            Some(true),
            "the dialog below stays open"
        );

        runtime
            .click_label("Delete file")
            .expect("reopen the alert");
        runtime
            .click_label("Delete permanently")
            .expect("confirm the deletion");
        assert_eq!(overlay_open(&runtime, Role::AlertDialog), Some(false));
        let texts = runtime.texts();
        assert!(texts.iter().any(|text| text.contains("file deleted")));
    }
}
