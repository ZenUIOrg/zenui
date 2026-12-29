//! `NativeSelect` 交互工作台：Default/Sm 尺寸、`NativeSelectOptGroup` 分组、首字键入、键盘导航与状态矩阵。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Label, NativeSelect, NativeSelectOptGroup,
    NativeSelectOption, NativeSelectSize,
};
use zenui::ui::{DirectionProp, NativeSelectContext, NativeSelectController};

/// `zenui::shadcn::NativeSelect` 交互工作台页面。
#[component]
pub fn NativeSelectPage(#[optional] direction: DirectionProp) -> MountResult<MountPlan> {
    let status = signal(Some(String::from("in-progress")));
    let department = signal(Some(String::from("frontend")));
    let status_controller = NativeSelectController::new();
    let status_focus_ctrl = status_controller.clone();

    let status_lbl = element_ref();
    let dept_lbl = element_ref();
    let invalid_lbl = element_ref();
    let readonly_lbl = element_ref();
    let disabled_lbl = element_ref();

    let status_ctx = NativeSelectContext::builder(status)
        .placeholder("Select status")
        .direction(direction.clone())
        .labelled_by(status_lbl)
        .on_value_change(move |next: String, _| status.set(Some(next)))
        .build();

    let dept_ctx = NativeSelectContext::builder(department)
        .placeholder("Choose team")
        .direction(direction.clone())
        .labelled_by(dept_lbl)
        .on_value_change(move |next: String, _| department.set(Some(next)))
        .build();

    let invalid_ctx = NativeSelectContext::builder(None::<String>)
        .placeholder("Select a priority")
        .direction(direction.clone())
        .labelled_by(invalid_lbl)
        .invalid(true)
        .build();

    let readonly_ctx = NativeSelectContext::builder("stable")
        .direction(direction.clone())
        .labelled_by(readonly_lbl)
        .read_only(true)
        .build();

    let disabled_ctx = NativeSelectContext::builder("locked")
        .direction(direction)
        .labelled_by(disabled_lbl)
        .disabled(true)
        .build();

    let summary_badge = memo(move || {
        format!(
            "Status: {} · Team: {}",
            status.get().unwrap_or_else(|| String::from("none")),
            department.get().unwrap_or_else(|| String::from("none"))
        )
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Default & Compact NativeSelect with OptGroups"</CardTitle>
                    <CardDescription>
                        "APG select-only combobox with anchored listbox popup, Arrow/Home/End/Escape focus restore, typeahead & logical RTL chevron."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{summary_badge}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-5 max-w-md">
                    <view class="flex flex-col gap-2 bg-transparent">
                        <Label ref={status_lbl}>"Issue Status (Default, h-8)"</Label>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <NativeSelect
                                context={status_ctx}
                                controller={status_controller}
                                class="w-56"
                            >
                                <NativeSelectOption context={status_ctx} value="" label="Select status" />
                                <NativeSelectOption context={status_ctx} value="todo" label="Todo" />
                                <NativeSelectOption context={status_ctx} value="in-progress" label="In Progress" />
                                <NativeSelectOption context={status_ctx} value="done" label="Done" />
                                <NativeSelectOption context={status_ctx} value="archived" label="Archived (disabled)" disabled={true} />
                            </NativeSelect>
                            <Button
                                aria:label="Reset status select"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Sm}
                                on:click={move || {
                                    status.set(Some(String::from("todo")));
                                    let _ = status_focus_ctrl.focus();
                                }}
                            >
                                "Set Todo"
                            </Button>
                        </view>
                    </view>

                    <view class="flex flex-col gap-2 bg-transparent">
                        <Label ref={dept_lbl}>"Department (Sm, h-7 + OptGroup)"</Label>
                        <NativeSelect
                            context={dept_ctx}
                            size={NativeSelectSize::Sm}
                            class="w-60"
                        >
                            <NativeSelectOptGroup label="Engineering">
                                <NativeSelectOption context={dept_ctx} value="frontend" label="Frontend & UI" />
                                <NativeSelectOption context={dept_ctx} value="rendering" label="GPU Rendering" />
                                <NativeSelectOption context={dept_ctx} value="runtime" label="Reactive Runtime" />
                            </NativeSelectOptGroup>
                            <NativeSelectOptGroup label="Design & Ops">
                                <NativeSelectOption context={dept_ctx} value="design" label="Design Systems" />
                                <NativeSelectOption context={dept_ctx} value="qa" label="Conformance QA" />
                            </NativeSelectOptGroup>
                        </NativeSelect>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"States Matrix (Invalid / Read-Only / Disabled)"</CardTitle>
                    <CardDescription>
                        "Destructive invalid border & ring, immutable read-only combobox & wrapper-level disabled dimming."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-4 max-w-md">
                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={invalid_lbl}>"Invalid Select"</Label>
                        <NativeSelect context={invalid_ctx} class="w-56">
                            <NativeSelectOption context={invalid_ctx} value="p0" label="P0 — Blocker" />
                            <NativeSelectOption context={invalid_ctx} value="p1" label="P1 — High" />
                        </NativeSelect>
                    </view>

                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={readonly_lbl}>"Read-Only Release Channel"</Label>
                        <NativeSelect context={readonly_ctx} class="w-56">
                            <NativeSelectOption context={readonly_ctx} value="stable" label="Stable Channel" />
                            <NativeSelectOption context={readonly_ctx} value="nightly" label="Nightly Channel" />
                        </NativeSelect>
                    </view>

                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={disabled_lbl}>"Disabled Select"</Label>
                        <NativeSelect context={disabled_ctx} class="w-56">
                            <NativeSelectOption context={disabled_ctx} value="locked" label="Locked by Policy" />
                        </NativeSelect>
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
