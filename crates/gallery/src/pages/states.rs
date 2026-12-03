//! 状态页面：disabled、read-only、loading 与 invalid 的静态矩阵。

use zenui::prelude::*;
use zenui::ui::{Textarea, TextareaOptions, TextareaValue};

/// 控件状态矩阵。
#[component]
pub(crate) fn StatesPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"States"</text>
            <text class="text-sm text-muted">
                "Disabled, read-only, loading and invalid are semantic states; paint follows the same tokens."
            </text>
            <view class="grid grid-cols-3 gap-4">
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Disabled"</text>
                    <button class="bg-control text-disabled rounded-md px-3 py-1" label="Disabled primary" disabled={true}>"Primary"</button>
                    <button class="bg-accent text-inverse rounded-md px-3 py-1 opacity-50" label="Disabled accent" disabled={true}>"Accent"</button>
                    <checkbox label="Disabled checkbox" checked={true} disabled={true} />
                    <text-input label="Disabled field" value="Cannot edit" disabled={true} />
                    <Textarea
                        label="Disabled notes"
                        value={TextareaValue::Uncontrolled(String::from("Cannot edit either"))}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new().rows(2).disabled(true)}
                    />
                </view>
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Read-only"</text>
                    <text-input label="Read-only field" value="Selectable text" read-only={true} />
                    <text-input label="Read-only password" value="secret" read-only={true} password={true} />
                    <Textarea
                        label="Read-only notes"
                        value={TextareaValue::Uncontrolled(String::from("Selectable\nmultiline text"))}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new().rows(2).read_only(true)}
                    />
                    <view class="flex-row gap-2 items-center">
                        <text class="text-xs text-muted">"Read-only keeps focus and selection."</text>
                    </view>
                </view>
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Loading"</text>
                    <button class="bg-control rounded-md px-3 py-1" label="Loading action" disabled={true}>"Loading..."</button>
                    <view class="flex-row gap-2 items-center">
                        <icon name="more-horizontal" class="w-4 h-4 text-muted" />
                        <text class="text-xs text-muted">"Fetching the next page"</text>
                    </view>
                    <view role="progressbar" label="Loading progress" value="35" value-min="0" value-max="100" class="w-full bg-control rounded-full" style:height={once(px(6.0))} />
                </view>
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Invalid"</text>
                    <text-input
                        label="Invalid field"
                        class="invalid:border-accent"
                        value=""
                        required={true}
                        invalid={true}
                        placeholder="Required"
                    />
                    <Textarea
                        label="Invalid notes"
                        value={TextareaValue::Uncontrolled(String::new())}
                        on_input={|_next: String| {}}
                        options={TextareaOptions::new()
                            .rows(2)
                            .required(true)
                            .invalid(true)
                            .placeholder("Required")
                            .error("This field is required.")}
                    />
                </view>
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Selected and pressed"</text>
                    <button class="bg-control aria-pressed:bg-accent aria-pressed:text-inverse rounded-md px-3 py-1" label="Pressed toggle" pressed={true}>"Pressed"</button>
                    <checkbox label="Checked box" checked={true} />
                    <view role="tab" label="Selected tab" selected={true} class="px-3 py-1 rounded-md bg-control selected:bg-accent selected:text-inverse">
                        <text class="text-sm">"Selected tab"</text>
                    </view>
                </view>
                <view class="flex-col gap-2 p-3 bg-surface border rounded-md">
                    <text class="text-sm font-semibold">"Mixed controls"</text>
                    <view class="flex-row gap-2 items-center">
                        <button class="bg-accent text-inverse rounded-md px-3 py-1" label="Enabled action">"Enabled"</button>
                        <button class="bg-control rounded-md px-3 py-1" label="Disabled neighbour" disabled={true}>"Disabled"</button>
                    </view>
                    <text class="text-xs text-muted">"Disabled siblings block input without changing layout."</text>
                </view>
            </view>
        </view>
    }
}
