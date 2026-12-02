//! 动作页面：按钮变体、语义选中、图标动作与表单提交。

use zenui::prelude::*;

/// 按钮、图标与提交动作。
#[component]
pub(crate) fn ActionsPage() -> MountResult<MountPlan> {
    let last = signal(String::from("none"));
    view! {
        <view role="main" class="flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Actions"</text>
            <text class="text-sm text-muted">
                "Buttons cover accent, neutral, destructive, selected, disabled and submit states."
            </text>
            <view class="flex-row flex-wrap gap-3 items-center">
                <button
                    class="bg-accent text-inverse rounded-md px-4 py-2 font-semibold hover:bg-accent-hover active:bg-accent-pressed"
                    label="Primary action"
                    access-key="p"
                    on:click={move || last.set(String::from("primary"))}
                >"Primary"</button>
                <button
                    class="bg-control rounded-md px-4 py-2 font-medium hover:bg-control-hover active:bg-control-pressed"
                    label="Secondary action"
                    on:click={move || last.set(String::from("secondary"))}
                >"Secondary"</button>
                <button
                    class="bg-danger text-inverse rounded-md px-4 py-2 font-medium"
                    label="Danger action"
                    on:click={move || last.set(String::from("danger"))}
                >"Delete"</button>
                <button
                    class="bg-control aria-pressed:bg-accent aria-pressed:text-inverse rounded-md px-4 py-2"
                    label="Selected action"
                    pressed={true}
                >"Selected"</button>
                <button
                    class="bg-control rounded-md px-4 py-2"
                    label="Disabled action"
                    disabled={true}
                >"Disabled"</button>
                <button
                    class="bg-control text-disabled rounded-md px-4 py-2"
                    label="Saving action"
                    disabled={true}
                >"Saving..."</button>
            </view>
            <view class="flex-row gap-3 items-center">
                <view
                    role="button"
                    label="Search"
                    class="flex-row gap-2 items-center px-3 py-2 bg-control rounded-md"
                    on:click={move || last.set(String::from("search"))}
                >
                    <icon name="search" class="w-4 h-4" />
                    <text class="text-sm">"Search"</text>
                </view>
                <view
                    role="button"
                    label="Add item"
                    class="flex-row gap-2 items-center px-3 py-2 bg-accent text-inverse rounded-md"
                    on:click={move || last.set(String::from("add"))}
                >
                    <icon name="plus" class="w-4 h-4" />
                    <text class="text-sm">"Add item"</text>
                </view>
            </view>
            <form
                class="flex-row gap-2 items-center p-3 bg-control rounded-md"
                on:submit={move |_event: &mut SubmitEvent| last.set(String::from("submit"))}
            >
                <text-input
                    class="bg-surface rounded-sm px-2 py-1"
                    label="Command"
                    placeholder="Type a command"
                />
                <button
                    type="submit"
                    class="bg-accent text-inverse rounded-md px-3 py-1"
                    label="Run command"
                >"Run"</button>
            </form>
            <text class="text-xs text-muted">{move || format!("Last action: {}", last.get())}</text>
        </view>
    }
}
