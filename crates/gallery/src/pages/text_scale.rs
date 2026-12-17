//! 文本缩放页面：px 与 em 在 100%/150% 辅助功能缩放下的差异。

use zenui::prelude::*;
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{Checkbox, TextField, TextFieldOptions, TextFieldValue, ToggleControlConfig};

/// px 与 em 的缩放差异。
#[component]
pub(crate) fn TextScalePage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"Text scale"</text>
            <text class="text-sm text-muted">
                "The matrix renders this page at 100% and 150% text scale; fixed px keeps its length."
            </text>
            <view class="flex flex-row gap-4">
                <view class="flex flex-col gap-1 p-3 bg-surface border rounded-md" style:width={once(px(240.0))}>
                    <text class="text-sm font-semibold">"Fixed 240 px"</text>
                    <text class="text-sm">"This box keeps its logical width at every text scale."</text>
                </view>
                <view class="flex flex-col gap-1 p-3 bg-surface border rounded-md" style:width={once(em(15.0))}>
                    <text class="text-sm font-semibold">"15 em"</text>
                    <text class="text-sm">"This box grows when the system text scale grows."</text>
                </view>
            </view>
            <view class="flex flex-col gap-1">
                <text class="text-xs">"text-xs: eleven points"</text>
                <text class="text-sm">"text-sm: twelve points"</text>
                <text class="text-base">"text-base: fourteen points"</text>
                <text class="text-lg">"text-lg: sixteen points"</text>
                <text class="text-xl">"text-xl: twenty points"</text>
            </view>
            <TextField
                label="Scaled editor"
                value={TextFieldValue::Uncontrolled(String::new())}
                on_input={|_next: String| {}}
                options={TextFieldOptions::new().placeholder("Every text size follows the scale")}
            />
            <view class="flex flex-row gap-2 items-center">
                <button class="bg-accent text-inverse rounded-md px-3 py-1" label="Scaled action">"Scaled action"</button>
                <Checkbox
                    checked={true}
                    label="Scaled checkbox"
                    config={ToggleControlConfig::default()}
                    on_change={|_next: bool, _: ChangeDetails| {}}
                />
            </view>
        </view>
    }
}
