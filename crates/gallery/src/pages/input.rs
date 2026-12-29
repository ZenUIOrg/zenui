//! `Input` 交互工作台：单行受控输入、密码显隐切换、字符上限计数、Enter 提交与状态矩阵。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Input, Label,
};
use zenui::ui::InputController;

/// `zenui::shadcn::Input` 交互工作台页面。
#[component]
pub fn InputPage() -> MountResult<MountPlan> {
    let email = signal(String::from("designer@zenui.dev"));
    let secret = signal(String::from("zenui-nova-2026"));
    let hide_secret = signal(true);
    let handle = signal(String::from("zenui_team"));
    let last_submitted = signal(String::from("Press Enter to submit"));
    let handle_controller = InputController::new();
    let handle_focus_ctrl = handle_controller.clone();

    let email_lbl = element_ref();
    let secret_lbl = element_ref();
    let handle_lbl = element_ref();
    let invalid_lbl = element_ref();
    let readonly_lbl = element_ref();
    let disabled_lbl = element_ref();

    let count_badge = memo(move || format!("{}/16 chars", handle.get().chars().count()));
    let toggle_label = memo(move || {
        if hide_secret.get() {
            String::from("Show")
        } else {
            String::from("Hide")
        }
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Single-Line Inputs"</CardTitle>
                    <CardDescription>
                        "Controlled text editing, reactive password masking, max-length enforcement, Enter submission & imperative InputController."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{last_submitted}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-col gap-2 max-w-md bg-transparent">
                        <Label ref={email_lbl}>"Work Email"</Label>
                        <Input
                            aria:label="Work Email"
                            labelled-by={email_lbl}
                            value={email}
                            placeholder={Read::Static(String::from("you@company.com"))}
                            on_value_change={move |next: String, _| email.set(next)}
                            on_submit={move |submitted: String, _| {
                                last_submitted.set(format!("Submitted: {submitted}"));
                            }}
                        />
                    </view>

                    <view class="flex flex-col gap-2 max-w-md bg-transparent">
                        <view class="flex flex-row items-center justify-between gap-2 bg-transparent">
                            <Label ref={secret_lbl}>"API Token (Reactive Password)"</Label>
                            <Button
                                aria:label="Toggle password visibility"
                                variant={ButtonVariant::Ghost}
                                size={ButtonSize::Xs}
                                on:click={move || hide_secret.set(!hide_secret.get())}
                            >
                                <text>{toggle_label}</text>
                            </Button>
                        </view>
                        <Input
                            aria:label="API Token"
                            labelled-by={secret_lbl}
                            value={secret}
                            password={hide_secret}
                            on_value_change={move |next: String, _| secret.set(next)}
                        />
                    </view>

                    <view class="flex flex-col gap-2 max-w-md bg-transparent">
                        <view class="flex flex-row items-center justify-between gap-2 bg-transparent">
                            <Label ref={handle_lbl}>"Workspace Handle (max 16)"</Label>
                            <Badge variant={BadgeVariant::Outline}>{count_badge}</Badge>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <Input
                                aria:label="Workspace Handle"
                                labelled-by={handle_lbl}
                                value={handle}
                                max_length={16usize}
                                controller={handle_controller}
                                on_value_change={move |next: String, _| handle.set(next)}
                            />
                            <Button
                                aria:label="Reset workspace handle"
                                variant={ButtonVariant::Outline}
                                size={ButtonSize::Sm}
                                on:click={move || {
                                    handle.set(String::from("zenui_team"));
                                    let _ = handle_focus_ctrl.focus();
                                }}
                            >
                                "Reset"
                            </Button>
                        </view>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"States Matrix (Invalid / Read-Only / Disabled)"</CardTitle>
                    <CardDescription>
                        "Explicit aria-invalid destructive ring, focusable read-only surface & disabled opacity/background."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-4 max-w-md">
                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={invalid_lbl}>"Invalid Input"</Label>
                        <Input
                            aria:label="Invalid Input"
                            labelled-by={invalid_lbl}
                            value="not-an-email"
                            invalid={true}
                        />
                    </view>

                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={readonly_lbl}>"Read-Only Input"</Label>
                        <Input
                            aria:label="Read-Only Input"
                            labelled-by={readonly_lbl}
                            value="ORG-9421-ZENUI"
                            read_only={true}
                        />
                    </view>

                    <view class="flex flex-col gap-1.5 bg-transparent">
                        <Label ref={disabled_lbl}>"Disabled Input"</Label>
                        <Input
                            aria:label="Disabled Input"
                            labelled-by={disabled_lbl}
                            value="Locked workspace ID"
                            disabled={true}
                        />
                    </view>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
