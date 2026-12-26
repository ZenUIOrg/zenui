//! `Checkbox` 交互工作台：三态（未选 / 已选 / 部分选中）、受控全选组、禁用/只读/错误态与 `Label` 联动。

use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Checkbox, Label,
};
use zenui::ui::CheckedState;

/// `zenui::shadcn::Checkbox` 交互工作台页面。
#[component]
pub fn CheckboxPage() -> MountResult<MountPlan> {
    let accept_terms = signal(true);
    let item_email = signal(true);
    let item_push = signal(false);
    let item_sms = signal(false);

    let parent_state = memo(move || {
        let count = usize::from(item_email.get())
            + usize::from(item_push.get())
            + usize::from(item_sms.get());
        match count {
            0 => CheckedState::Unchecked,
            3 => CheckedState::Checked,
            _ => CheckedState::Indeterminate,
        }
    });
    let summary = memo(move || match parent_state.get() {
        CheckedState::Unchecked => String::from("0 / 3 enabled"),
        CheckedState::Indeterminate => {
            let count = usize::from(item_email.get())
                + usize::from(item_push.get())
                + usize::from(item_sms.get());
            format!("{count} / 3 enabled (indeterminate)")
        }
        CheckedState::Checked => String::from("3 / 3 enabled"),
    });

    let terms_label = element_ref();
    let all_label = element_ref();
    let email_label = element_ref();
    let push_label = element_ref();
    let sms_label = element_ref();
    let invalid_label = element_ref();
    let disabled_label = element_ref();
    let readonly_label = element_ref();

    view! {
        <view class="w-full h-full overflow-y-auto flex flex-col gap-6 pe-2 bg-transparent">
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Tri-State Parent & Child Checkboxes"</CardTitle>
                    <CardDescription>
                        "Click the parent checkbox to cycle indeterminate → all checked → none, or toggle individual channels."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{summary}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Checkbox
                            aria:label="All notifications"
                            labelled-by={all_label}
                            checked={parent_state}
                            on_checked_change={move |next: bool, _| {
                                item_email.set(next);
                                item_push.set(next);
                                item_sms.set(next);
                            }}
                        />
                        <Label ref={all_label}>"All notifications"</Label>
                    </view>

                    <view class="ps-6 flex flex-col gap-3 border-s border-border bg-transparent">
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <Checkbox
                                aria:label="Email alerts"
                                labelled-by={email_label}
                                checked={item_email}
                                on_checked_change={move |next: bool, _| item_email.set(next)}
                            />
                            <Label ref={email_label}>"Email alerts"</Label>
                        </view>
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <Checkbox
                                aria:label="Push alerts"
                                labelled-by={push_label}
                                checked={item_push}
                                on_checked_change={move |next: bool, _| item_push.set(next)}
                            />
                            <Label ref={push_label}>"Push alerts"</Label>
                        </view>
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <Checkbox
                                aria:label="SMS alerts"
                                labelled-by={sms_label}
                                checked={item_sms}
                                on_checked_change={move |next: bool, _| item_sms.set(next)}
                            />
                            <Label ref={sms_label}>"SMS alerts"</Label>
                        </view>
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"States Matrix (Normal / Invalid / Read-Only / Disabled)"</CardTitle>
                    <CardDescription>
                        "Peer-disabled labels automatically dim alongside disabled checkboxes; aria-invalid applies destructive ring."
                    </CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row items-center justify-between gap-4 bg-transparent">
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <Checkbox
                                aria:label="Accept terms"
                                labelled-by={terms_label}
                                checked={accept_terms}
                                on_checked_change={move |next: bool, _| accept_terms.set(next)}
                            />
                            <Label ref={terms_label}>"Accept terms and conditions"</Label>
                        </view>
                        <Button
                            aria:label="Reset terms checkbox"
                            variant={ButtonVariant::Outline}
                            size={ButtonSize::Xs}
                            on:click={move || accept_terms.set(!accept_terms.get())}
                        >
                            "Flip"
                        </Button>
                    </view>

                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Checkbox
                            aria:label="Required consent"
                            labelled-by={invalid_label}
                            checked={false}
                            required={true}
                            aria:invalid={true}
                        />
                        <Label ref={invalid_label}>"Invalid / required unchecked"</Label>
                    </view>

                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Checkbox
                            aria:label="Read-only verified"
                            labelled-by={readonly_label}
                            checked={true}
                            read_only={true}
                        />
                        <Label ref={readonly_label}>"Read-only checked (focusable, immutable)"</Label>
                    </view>

                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Checkbox
                            aria:label="Disabled checkbox"
                            labelled-by={disabled_label}
                            checked={true}
                            disabled={true}
                        />
                        <Label ref={disabled_label}>"Disabled checked with peer-disabled label"</Label>
                    </view>
                </CardContent>
            </Card>
        </view>
    }
}
