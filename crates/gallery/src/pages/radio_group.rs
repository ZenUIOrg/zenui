//! `RadioGroup` 交互工作台：字符串键单选、方向键自动激活、禁用项跳过与只读模式。

use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Card, CardAction, CardContent, CardDescription, CardHeader, CardTitle,
    Label, RadioGroup, RadioGroupItem,
};
use zenui::ui::{DirectionProp, RadioGroupContext, RadioOrientation};

/// `zenui::shadcn::RadioGroup` 交互工作台页面。
#[component]
pub fn RadioGroupPage(#[optional] direction: DirectionProp) -> MountResult<MountPlan> {
    let plan = signal(Some(String::from("comfortable")));
    let plan_badge = memo(move || plan.get().unwrap_or_else(|| String::from("none")));

    let group_ctx = RadioGroupContext::builder(plan)
        .orientation(RadioOrientation::Vertical)
        .direction(direction.clone())
        .on_value_change(move |next: String, _| plan.set(Some(next)))
        .build();

    let readonly_ctx = RadioGroupContext::builder("pro")
        .orientation(RadioOrientation::Horizontal)
        .direction(direction)
        .read_only(true)
        .build();

    let l_default = element_ref();
    let l_comfortable = element_ref();
    let l_compact = element_ref();
    let l_legacy = element_ref();
    let l_free = element_ref();
    let l_pro = element_ref();

    view! {
        <view class="w-full h-full overflow-y-auto flex flex-col gap-6 pe-2 bg-transparent">
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Interactive RadioGroup"</CardTitle>
                    <CardDescription>
                        "String-keyed RadioGroup with roving tab stop, arrow-key auto-selection, and disabled-item skipping."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{plan_badge}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent>
                    <RadioGroup aria:label="Display density" context={group_ctx}>
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <RadioGroupItem
                                aria:label="Default density"
                                labelled-by={l_default}
                                context={group_ctx}
                                value="default"
                            />
                            <Label ref={l_default}>"Default"</Label>
                        </view>
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <RadioGroupItem
                                aria:label="Comfortable density"
                                labelled-by={l_comfortable}
                                context={group_ctx}
                                value="comfortable"
                            />
                            <Label ref={l_comfortable}>"Comfortable"</Label>
                        </view>
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <RadioGroupItem
                                aria:label="Compact density"
                                labelled-by={l_compact}
                                context={group_ctx}
                                value="compact"
                            />
                            <Label ref={l_compact}>"Compact"</Label>
                        </view>
                        <view class="flex flex-row items-center gap-3 bg-transparent">
                            <RadioGroupItem
                                aria:label="Legacy density (disabled)"
                                labelled-by={l_legacy}
                                context={group_ctx}
                                value="legacy"
                                disabled={true}
                            />
                            <Label ref={l_legacy}>"Legacy (disabled)"</Label>
                        </view>
                    </RadioGroup>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Horizontal Read-Only Group"</CardTitle>
                    <CardDescription>
                        "Arrow keys move roving focus across items without mutating the selected value."
                    </CardDescription>
                </CardHeader>
                <CardContent>
                    <RadioGroup
                        aria:label="Subscription tier"
                        context={readonly_ctx}
                        class="flex flex-row gap-6"
                    >
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <RadioGroupItem
                                aria:label="Free tier"
                                labelled-by={l_free}
                                context={readonly_ctx}
                                value="free"
                            />
                            <Label ref={l_free}>"Free"</Label>
                        </view>
                        <view class="flex flex-row items-center gap-2 bg-transparent">
                            <RadioGroupItem
                                aria:label="Pro tier"
                                labelled-by={l_pro}
                                context={readonly_ctx}
                                value="pro"
                            />
                            <Label ref={l_pro}>"Pro"</Label>
                        </view>
                    </RadioGroup>
                </CardContent>
            </Card>
        </view>
    }
}
