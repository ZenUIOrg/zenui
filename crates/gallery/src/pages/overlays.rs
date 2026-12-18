//! 浮层页面：悬停提示、hover card、模态对话框与确认对话框。

use zenui::prelude::*;
use zenui::style::vocabulary::{PlacementAlign, PlacementSide};
use zenui::ui::{
    AlertDialog, AlertDialogOptions, Dialog, DialogController, DialogOpen, DialogOptions,
    HoverCard, Tooltip, TooltipController, TooltipOptions,
};

/// 锚定提示、交互 hover card、模态 Dialog 与嵌套的 AlertDialog。
///
/// 悬停提示由真实组件承载：悬停或焦点在触发器上按 500 毫秒延迟打开，Escape
/// 与指针离开关闭；页面顶部的触发器贴近视口上缘，场景因此把它翻转到下方。
#[component]
pub(crate) fn OverlaysPage() -> MountResult<MountPlan> {
    // 这个触发器贴视口上缘，刻意关闭箭头以演示 flip：声明箭头的提示会保持
    // 请求边并 clamp，箭头才能与解析边一致。
    let edge_tip = TooltipController::new(
        TooltipOptions::default()
            .side(PlacementSide::Top)
            .align(PlacementAlign::Start)
            .arrow(false),
    )?;
    let top_tip = TooltipController::new(TooltipOptions::default().side(PlacementSide::Top))?;
    let bottom_tip = TooltipController::new(TooltipOptions::default().side(PlacementSide::Bottom))?;
    let left_tip = TooltipController::new(TooltipOptions::default().side(PlacementSide::Left))?;
    let right_tip = TooltipController::new(TooltipOptions::default().side(PlacementSide::Right))?;
    let disabled_tip = TooltipController::new(TooltipOptions::default().disabled(true))?;
    let card = TooltipController::new(TooltipOptions::hover_card())?;
    let last = signal(String::from("none"));
    let dialog =
        DialogController::new(DialogOptions::default().open(DialogOpen::Uncontrolled(true)))?;
    let open_dialog = dialog.clone();
    let cancel_dialog = dialog.clone();
    let rename_dialog = dialog.clone();
    let alert = DialogController::new(DialogOptions::default())?;
    let open_alert = alert.clone();
    let last_rename = last;
    let last_confirm = last;
    let last_profile = last;
    view! {
        <view role="main" class="flex flex-col gap-4 px-6 pb-6 bg-surface">
            <view class="flex flex-row items-center gap-3">
                <Tooltip
                    label="Opens the help topic"
                    trigger_label="Show help"
                    controller={edge_tip}
                    trigger={move || view! { <text>"Show help"</text> }}
                >
                    <view class="flex flex-col gap-1">
                        <text>"Opens the help topic."</text>
                        <text>"Opened after a 500 ms delay."</text>
                        <text>"Escape closes it while focus is on the trigger."</text>
                    </view>
                </Tooltip>
                <text class="text-xs text-muted">
                    "This trigger sits at the top edge; without an arrow the tooltip flips below it."
                </text>
            </view>
            <text class="text-xl font-bold">"Overlays"</text>
            <text class="text-sm text-muted">
                "Hover or focus a trigger: the tooltip opens after 500 ms. Arrowed tooltips keep the requested side and clamp inside the viewport; Escape closes them while focus is on the trigger or inside the tooltip, and pointer leave also closes them. The hover card keeps interactive content open while the pointer is inside."
            </text>
            <view class="flex flex-row justify-center gap-3 items-center">
                <Tooltip
                    label="Anchored below the trigger"
                    trigger_label="Show bottom tip"
                    controller={bottom_tip}
                    trigger={move || view! { <text>"Bottom"</text> }}
                >
                    <text>"Anchored below the trigger."</text>
                </Tooltip>
                <Tooltip
                    label="Anchored above the trigger"
                    trigger_label="Show top tip"
                    controller={top_tip}
                    trigger={move || view! { <text>"Top"</text> }}
                >
                    <text>"Anchored above the trigger."</text>
                </Tooltip>
                <Tooltip
                    label="Pinned to the left side"
                    trigger_label="Show left tip"
                    controller={left_tip}
                    trigger={move || view! { <text>"Left"</text> }}
                >
                    <text>"Pinned to the left side."</text>
                </Tooltip>
                <Tooltip
                    label="Pinned to the right side"
                    trigger_label="Show right tip"
                    controller={right_tip}
                    trigger={move || view! { <text>"Right"</text> }}
                >
                    <text>"Pinned to the right side."</text>
                </Tooltip>
                <Tooltip
                    label="Disabled trigger never opens"
                    trigger_label="Disabled tip"
                    controller={disabled_tip}
                    trigger={move || view! { <text>"Disabled"</text> }}
                >
                    <text>"Disabled trigger never opens."</text>
                </Tooltip>
            </view>
            <view class="flex flex-row items-center gap-3">
                <HoverCard
                    label="Account details"
                    trigger_label="Account"
                    controller={card}
                    trigger={move || view! { <text>"Account"</text> }}
                >
                    <view class="flex flex-col gap-2">
                        <text class="text-sm font-semibold">"Ada Lovelace"</text>
                        <text class="text-xs text-muted">"Mathematician"</text>
                        <button
                            class="bg-control rounded-md px-3 py-1"
                            label="Open profile"
                            on:click={move || last_profile.set(String::from("profile opened"))}
                        >"Open profile"</button>
                    </view>
                </HoverCard>
                <text class="text-xs text-muted">
                    "The hover card stays open while the pointer is inside; Escape closes it when focus is in the trigger or card."
                </text>
            </view>
            <view class="flex flex-row gap-3 items-center">
                <button
                    class="bg-control rounded-md px-3 py-1"
                    label="Open dialog"
                    on:click={move || open_dialog.open()}
                >"Open dialog"</button>
                <text class="text-xs text-muted">
                    "The disabled trigger never opens a tooltip."
                </text>
            </view>
            <view class="flex flex-col gap-2 p-4 bg-control rounded-md" style:height={once(px(240.0))}>
                <text class="text-sm text-muted">"Page content stays painted under the overlay layer."</text>
                <text class="text-sm">"Use the buttons above to open the dialog."</text>
                <text class="text-xs text-muted">{move || format!("Last overlay action: {}", last.get())}</text>
            </view>
            <Dialog
                title="Rename this file?"
                description="The modal scope blocks focus and pointer input behind it."
                controller={dialog}
            >
                <text class="text-sm text-muted">
                    "Choose an action; the dialog traps focus until it closes."
                </text>
                <view class="flex flex-row justify-between items-center gap-2">
                    <button
                        class="bg-control rounded-md px-3 py-1"
                        label="Cancel rename"
                        on:click={move || {
                            cancel_dialog.close();
                            last_rename.set(String::from("dialog cancelled"));
                        }}
                    >"Cancel"</button>
                    <view class="flex flex-row gap-2">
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

    fn scene_of(runtime: &Runtime) -> zenui_render::Scene {
        use zenui_render::{InteractionPaths, Scene, SceneCache, SceneEnv, Viewport};

        let snapshot = runtime.presentation().expect("snapshot");
        let viewport = Viewport::new(960.0, 720.0, 1.0).expect("viewport");
        let mut cache =
            SceneCache::with_text_assets(crate::assets::text_assets()).expect("text assets");
        Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene")
    }

    #[test]
    fn the_dialog_starts_open_and_closes_from_its_own_action() {
        let mut runtime = Runtime::new();
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        assert_eq!(overlay_open(&runtime, Role::Dialog), Some(true));
        let error = runtime
            .click_label("Show help")
            .expect_err("the modal dialog blocks the page");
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

        let report = runtime
            .click_label("Show help")
            .expect("the page is interactive again");
        assert!(report.is_ok(), "{:?}", report.errors());
    }

    #[test]
    fn the_tooltip_opens_after_the_delay_and_escape_closes_it() {
        use std::time::Duration;

        fn any_overlay_open(runtime: &Runtime) -> bool {
            runtime.presentation().is_ok_and(|snapshot| {
                snapshot.elements().any(|element| {
                    element.tag() == "overlay"
                        && element.attr("open").and_then(|attr| attr.as_bool()) == Some(true)
                })
            })
        }

        let clock = FakeClock::new();
        let mut runtime = Runtime::with_clock(clock.clone());
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        runtime
            .click_label("Cancel rename")
            .expect("close the modal dialog first");
        assert!(!any_overlay_open(&runtime));

        let trigger = runtime
            .presentation()
            .expect("snapshot")
            .find_label("Show help")
            .expect("the tooltip trigger")
            .id();
        runtime.focus_node(trigger).expect("focus the trigger");
        clock.advance(Duration::from_millis(499));
        runtime.dispatch_tick().expect("tick before the delay");
        assert!(!any_overlay_open(&runtime));
        clock.advance(Duration::from_millis(1));
        runtime.dispatch_tick().expect("tick at the delay");
        assert!(any_overlay_open(&runtime));

        runtime.keydown_node(trigger, Key::Escape).expect("escape");
        assert!(!any_overlay_open(&runtime));
    }

    #[test]
    fn the_top_edge_tooltip_flips_and_the_scene_arrow_follows_the_resolved_side() {
        use zenui_render::{InteractionPaths, Scene, SceneCache, SceneEnv, Viewport};

        let clock = FakeClock::new();
        let mut runtime = Runtime::with_clock(clock.clone());
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        runtime
            .click_label("Cancel rename")
            .expect("close the modal dialog first");
        let trigger = runtime
            .presentation()
            .expect("snapshot")
            .find_label("Show help")
            .expect("the top-edge trigger")
            .id();
        runtime.focus_node(trigger).expect("focus the trigger");
        clock.advance(std::time::Duration::from_millis(500));
        runtime.dispatch_tick().expect("open the tooltip");

        let snapshot = runtime.presentation().expect("snapshot");
        let viewport = Viewport::new(960.0, 720.0, 1.0).expect("viewport");
        let mut cache =
            SceneCache::with_text_assets(crate::assets::text_assets()).expect("text assets");
        let scene = Scene::build_cached(
            &snapshot,
            viewport,
            &SceneEnv::default(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");
        let overlay = snapshot
            .elements()
            .find(|element| {
                element.tag() == "overlay"
                    && element.attr("open").and_then(|attr| attr.as_bool()) == Some(true)
            })
            .expect("the open tooltip root")
            .id();
        let placement = scene.placement(overlay).expect("resolved placement");
        assert_eq!(
            placement.side(),
            PlacementSide::Bottom,
            "the top-edge tooltip flips below its trigger"
        );
        assert!(placement.flipped());
        let arrow = scene
            .overlay_arrow(overlay, 8.0)
            .expect("the anchored tooltip has an arrow");
        assert_eq!(
            arrow.side(),
            PlacementSide::Bottom,
            "the arrow follows the resolved side"
        );
        let rect = scene.node(overlay).expect("geometry").rect();
        assert_eq!(arrow.center().y, rect.y);
    }

    #[test]
    fn an_arrowed_tooltip_paints_its_chevron_on_the_anchor_facing_edge() {
        use zenui::presentation::SnapshotAttr;

        let clock = FakeClock::new();
        let mut runtime = Runtime::with_clock(clock.clone());
        runtime
            .mount(|| view! { <OverlaysPage /> })
            .expect("mount overlays");
        runtime
            .click_label("Cancel rename")
            .expect("close the modal dialog first");
        let trigger = runtime
            .presentation()
            .expect("snapshot")
            .find_label("Show bottom tip")
            .expect("the arrowed trigger")
            .id();
        runtime.focus_node(trigger).expect("focus the trigger");
        clock.advance(std::time::Duration::from_millis(500));
        runtime.dispatch_tick().expect("open the tooltip");

        let snapshot = runtime.presentation().expect("snapshot");
        let overlay = snapshot
            .elements()
            .find(|element| {
                element.tag() == "overlay"
                    && element.attr("open").and_then(|attr| attr.as_bool()) == Some(true)
            })
            .expect("the open tooltip root")
            .id();
        let scene = scene_of(&runtime);
        let placement = scene.placement(overlay).expect("resolved placement");
        assert_eq!(placement.side(), PlacementSide::Bottom);
        assert!(!placement.flipped());
        let arrow = scene
            .overlay_arrow(overlay, 8.0)
            .expect("the anchored tooltip has an arrow");
        assert_eq!(arrow.side(), PlacementSide::Bottom);
        let panel = scene.node(overlay).expect("panel geometry").rect();
        assert_eq!(
            arrow.center().y,
            panel.y,
            "the scene arrow sits on the anchor-facing top edge"
        );

        let icon = scene
            .elements()
            .iter()
            .find(|element| element.tag() == "icon")
            .expect("the panel paints a chevron");
        assert_eq!(
            snapshot
                .elements()
                .find(|element| element.id() == icon.id())
                .and_then(|element| element.attr("name"))
                .and_then(SnapshotAttr::as_text),
            Some("chevron-up"),
            "a bottom placement points at the trigger above"
        );
        assert!(
            icon.rect().y - panel.y < 32.0,
            "the chevron sits on the anchor-facing edge of the panel"
        );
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
