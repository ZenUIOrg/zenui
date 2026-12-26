//! `Switch` 交互工作台：Default 与 Sm 双尺寸、受控即时切换、LTR/RTL 滑块镜像与禁用/只读/错误态。

use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle,
    Label, Switch, SwitchSize,
};

/// `zenui::shadcn::Switch` 交互工作台页面。
#[component]
pub fn SwitchPage() -> MountResult<MountPlan> {
    let airplane = signal(false);
    let compact = signal(true);
    let badge_text = memo(move || {
        format!(
            "Airplane: {} · Compact: {}",
            if airplane.get() { "On" } else { "Off" },
            if compact.get() { "On" } else { "Off" },
        )
    });

    let airplane_label = element_ref();
    let compact_label = element_ref();
    let invalid_label = element_ref();
    let disabled_label = element_ref();
    let readonly_label = element_ref();

    view! {
        <view class="w-full h-full overflow-y-auto flex flex-col gap-6 pe-2 bg-transparent">
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive Switches (Default & Sm)"</CardTitle>
                    <CardDescription>
                        "Instant binary toggles with smooth GPU thumb translation in both LTR and RTL."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{badge_text}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="flex flex-col gap-5">
                    <view class="flex flex-row items-center justify-between gap-4 p-3 rounded-lg border border-border bg-transparent">
                        <view class="flex flex-col gap-0.5 bg-transparent">
                            <Label ref={airplane_label}>"Airplane Mode"</Label>
                            <text class="text-xs text-muted-foreground">"Default size (32 × 18.4px track, 16px thumb)"</text>
                        </view>
                        <Switch
                            aria:label="Airplane Mode"
                            labelled-by={airplane_label}
                            checked={airplane}
                            on_checked_change={move |next: bool, _| airplane.set(next)}
                        />
                    </view>

                    <view class="flex flex-row items-center justify-between gap-4 p-3 rounded-lg border border-border bg-transparent">
                        <view class="flex flex-col gap-0.5 bg-transparent">
                            <Label ref={compact_label}>"Compact Density"</Label>
                            <text class="text-xs text-muted-foreground">"Sm size (24 × 14px track, 12px thumb)"</text>
                        </view>
                        <Switch
                            aria:label="Compact Density"
                            labelled-by={compact_label}
                            size={SwitchSize::Sm}
                            checked={compact}
                            on_checked_change={move |next: bool, _| compact.set(next)}
                        />
                    </view>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"States Matrix"</CardTitle>
                    <CardDescription>"Invalid destructive ring, disabled peer dimming, and read-only lock."</CardDescription>
                </CardHeader>
                <CardContent class="flex flex-col gap-4">
                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Switch
                            aria:label="Invalid switch"
                            labelled-by={invalid_label}
                            checked={false}
                            aria:invalid={true}
                        />
                        <Label ref={invalid_label}>"Invalid unchecked switch"</Label>
                    </view>
                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Switch
                            aria:label="Disabled switch"
                            labelled-by={disabled_label}
                            checked={true}
                            disabled={true}
                        />
                        <Label ref={disabled_label}>"Disabled on switch"</Label>
                    </view>
                    <view class="flex flex-row items-center gap-3 bg-transparent">
                        <Switch
                            aria:label="Read-only switch"
                            labelled-by={readonly_label}
                            checked={true}
                            read_only={true}
                        />
                        <Label ref={readonly_label}>"Read-only locked switch"</Label>
                    </view>
                </CardContent>
            </Card>
        </view>
    }
}
