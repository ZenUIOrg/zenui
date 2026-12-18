//! 高对比度页面：边框、焦点环与对比样本。
//!
//! 页面不读取系统偏好；高对比度单元由矩阵的固定主题与 `SceneEnv` 标志提供。

use zenui::prelude::*;
use zenui::ui::behavior::kernel::ChangeDetails;
use zenui::ui::{
    Button, ButtonOptions, ButtonVariant, Checkbox, TextField, TextFieldOptions, TextFieldValue,
    ToggleControlConfig,
};

/// 高对比度主题下的边框、焦点环与对比样本。
#[component]
pub(crate) fn HighContrastPage() -> MountResult<MountPlan> {
    view! {
        <view role="main" class="flex flex-col gap-4 p-6 bg-surface">
            <text class="text-xl font-bold">"High contrast"</text>
            <text class="text-sm text-muted">
                "The high-contrast cell maps every color role to the fixed sample system palette."
            </text>
            <view class="flex flex-row gap-4">
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md" style:width={once(px(260.0))}>
                    <text class="text-sm font-semibold">"Borders and text"</text>
                    <view class="p-2 border rounded-sm">
                        <text class="text-sm">"Window text on window"</text>
                    </view>
                    <view class="p-2 bg-accent rounded-sm">
                        <text class="text-sm text-inverse">"Highlight text on highlight"</text>
                    </view>
                    <view class="p-2 bg-control rounded-sm">
                        <text class="text-sm text-muted">"Secondary text on button face"</text>
                    </view>
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md" style:width={once(px(260.0))}>
                    <text class="text-sm font-semibold">"Focus rings"</text>
                    <view class="p-2 bg-surface rounded-md ring">
                        <text class="text-sm">"ring"</text>
                    </view>
                    <view class="p-2 bg-surface rounded-md ring-2">
                        <text class="text-sm">"ring-2"</text>
                    </view>
                    <view class="p-2 bg-surface rounded-md ring ring-border">
                        <text class="text-sm">"ring with border color"</text>
                    </view>
                </view>
                <view class="flex flex-col gap-2 p-3 bg-surface border rounded-md" style:width={once(px(260.0))}>
                    <text class="text-sm font-semibold">"Controls"</text>
                    <view class="flex flex-row gap-2 items-center">
                        <Button
                            label="Contrast action"
                            on_click={|| {}}
                            options={ButtonOptions::default().variant(ButtonVariant::Primary)}
                        />
                        <Button
                            label="Contrast secondary"
                            on_click={|| {}}
                            options={ButtonOptions::default()}
                        />
                    </view>
                    <view class="flex flex-row gap-2 items-center">
                        <Checkbox
                            checked={true}
                            label="Contrast checked"
                            config={ToggleControlConfig::default()}
                            on_change={|_next: bool, _: ChangeDetails| {}}
                        />
                        <TextField
                            label="Contrast input"
                            value={TextFieldValue::Uncontrolled(String::new())}
                            on_input={|_next: String| {}}
                            options={TextFieldOptions::new().placeholder("Input")}
                        />
                    </view>
                </view>
            </view>
            <view class="flex flex-row gap-2 items-center">
                <icon name="eye" class="w-6 h-6" />
                <text class="text-sm">"Icons consume the same palette-derived text color."</text>
            </view>
        </view>
    }
}
