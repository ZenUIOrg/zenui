//! 表单页面：字段标签、值、禁用/只读/无效状态、复选框与提交。

use zenui::prelude::*;
use zenui::ui::{SearchInput, SearchInputOptions, TextFieldValue, Textarea, TextareaOptions};

/// 文本输入、搜索、多行输入、复选框与表单提交。
#[component]
pub(crate) fn FormsPage() -> MountResult<MountPlan> {
    let email_label = element_ref();
    let email = signal(String::from("ada@example.com"));
    let search = signal(String::from("components"));
    let notes = signal(String::from("Deterministic layout notes."));
    let subscribe = signal(true);
    let submitted = signal(0_i32);
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Forms"</text>
            <text class="text-sm text-muted">
                "Fields cover labels, values, required, invalid, disabled, read-only, password, search and multiline."
            </text>
            <view class="flex-col gap-1" style:width={once(px(360.0))}>
                <SearchInput
                    label="Search components"
                    value={TextFieldValue::Controlled(search)}
                    on_input={move |next: String| search.set(next)}
                    options={SearchInputOptions::new()
                        .placeholder("Search the gallery")
                        .access_key('f')
                        .on_search(move || submitted.set(submitted.get() + 1))}
                />
            </view>
            <form
                class="flex-col gap-3"
                on:submit={move |_event: &mut SubmitEvent| submitted.set(submitted.get() + 1)}
            >
                <view class="flex-col gap-1">
                    <text ref={email_label} class="text-sm font-medium">"Email address"</text>
                    <text-input
                        label="Email"
                        labelled-by={email_label}
                        value={email}
                        placeholder="you@example.com"
                        required={true}
                        on:input={move |next: String| email.set(next)}
                    />
                </view>
                <view class="flex-col gap-1">
                    <text class="text-sm font-medium">"Recovery email"</text>
                    <text-input
                        label="Recovery email"
                        class="invalid:border-accent"
                        value="not-an-address"
                        required={true}
                        invalid={true}
                    />
                    <text role="alert" label="Email error" class="text-xs text-muted">
                        "Enter a valid email address."
                    </text>
                </view>
                <view class="flex-row gap-4">
                    <view class="flex-col gap-1" style:width={once(px(280.0))}>
                        <Textarea
                            label="Notes"
                            value={notes}
                            on_input={move |next: String| notes.set(next)}
                            options={TextareaOptions::new()
                                .rows(3)
                                .max_length(120)
                                .placeholder("Write a note")
                                .description("Visible to reviewers.")}
                        />
                    </view>
                    <view class="flex-col gap-2">
                        <checkbox
                            label="Subscribe"
                            checked={subscribe}
                            on:change={move |next: bool| subscribe.set(next)}
                        />
                        <checkbox label="Checked by default" checked={true} />
                        <checkbox label="Indeterminate" checked={false} indeterminate={true} />
                        <checkbox label="Disabled checked" checked={true} disabled={true} />
                    </view>
                </view>
                <view class="flex-row gap-3">
                    <view class="flex-col gap-1">
                        <text class="text-sm font-medium">"Password"</text>
                        <text-input label="Password" value="secret" password={true} />
                    </view>
                    <view class="flex-col gap-1">
                        <text class="text-sm font-medium">"Locked"</text>
                        <text-input label="Locked value" value="Read only" read-only={true} />
                    </view>
                    <view class="flex-col gap-1">
                        <text class="text-sm font-medium">"Unavailable"</text>
                        <text-input label="Disabled value" value="Disabled" disabled={true} />
                    </view>
                </view>
                <view class="flex-row gap-3 items-center">
                    <button
                        type="submit"
                        class="bg-accent text-inverse rounded-md px-4 py-2 font-semibold"
                        label="Save profile"
                    >"Save profile"</button>
                    <button class="bg-control rounded-md px-4 py-2" label="Cancel">"Cancel"</button>
                    <text class="text-xs text-muted">{move || format!("Submitted {} time(s)", submitted.get())}</text>
                </view>
            </form>
        </view>
    }
}
