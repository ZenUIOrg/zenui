//! `Field` 交互工作台：10 部件表单结构、`@container/field-group` 响应式排版、整卡选择与动态去重 `FieldError`。

use super::GalleryPageScroll;
use zenui::prelude::*;
use zenui::shadcn::{
    Badge, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardAction, CardContent,
    CardDescription, CardHeader, CardTitle, Checkbox, Field, FieldContent, FieldDescription,
    FieldError, FieldGroup, FieldLabel, FieldLegend, FieldLegendVariant, FieldOrientation,
    FieldSeparator, FieldSet, FieldTitle, Input, Switch,
};

/// `zenui::shadcn::Field` 交互工作台页面。
#[component]
pub fn FieldPage() -> MountResult<MountPlan> {
    let username = signal(String::from("zen"));
    let email = signal(String::from("bad-email"));
    let show_errors = signal(true);
    let marketing = signal(true);
    let plan_pro = signal(true);
    let plan_enterprise = signal(false);

    let username_lbl = element_ref();
    let email_lbl = element_ref();
    let marketing_lbl = element_ref();

    let errors_list = memo(move || {
        if !show_errors.get() {
            return Vec::new();
        }
        let mut errs = Vec::new();
        if username.get().trim().len() < 4 {
            errs.push(String::from("Username must be at least 4 characters."));
            errs.push(String::from("Username must be at least 4 characters."));
        }
        if !email.get().contains('@') {
            errs.push(String::from("Enter a valid email address with '@'."));
        }
        errs
    });
    let has_err = memo(move || !errors_list.get().is_empty());
    let status_badge = memo(move || {
        let n = errors_list.get().len();
        if n == 0 {
            String::from("Valid")
        } else {
            format!("{n} raw errors (deduped)")
        }
    });

    view! {
        <GalleryPageScroll>
            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"FieldSet, FieldGroup, FieldSeparator & Live FieldError"</CardTitle>
                    <CardDescription>
                        "10-part semantic form layout with automatic blank-filtering & deduplicated FieldError alerts."
                    </CardDescription>
                    <CardAction>
                        <Badge variant={BadgeVariant::Secondary}>{status_badge}</Badge>
                    </CardAction>
                </CardHeader>
                <CardContent class="max-w-xl">
                    <FieldSet>
                        <FieldLegend variant={FieldLegendVariant::Legend}>"Account Credentials"</FieldLegend>
                        <FieldDescription>
                            "Type a longer username or add '@' to watch FieldError transition between list, single line & hidden."
                        </FieldDescription>

                        <FieldGroup>
                            <Field invalid={has_err}>
                                <FieldLabel ref={username_lbl}>"Username"</FieldLabel>
                                <Input
                                    aria:label="Username"
                                    labelled-by={username_lbl}
                                    value={username}
                                    invalid={has_err}
                                    on_value_change={move |next: String, _| username.set(next)}
                                />
                                <FieldDescription>"Public handle shown in workspace activity."</FieldDescription>
                            </Field>

                            <Field invalid={has_err}>
                                <FieldLabel ref={email_lbl}>"Email Address"</FieldLabel>
                                <Input
                                    aria:label="Email Address"
                                    labelled-by={email_lbl}
                                    value={email}
                                    invalid={has_err}
                                    on_value_change={move |next: String, _| email.set(next)}
                                />
                                <FieldError errors={errors_list} />
                            </Field>

                            <FieldSeparator>"Preferences"</FieldSeparator>

                            <Field orientation={FieldOrientation::Horizontal}>
                                <FieldContent>
                                    <FieldLabel ref={marketing_lbl}>"Product updates"</FieldLabel>
                                    <FieldDescription>"Receive quarterly release summaries."</FieldDescription>
                                </FieldContent>
                                <Switch
                                    aria:label="Product updates"
                                    labelled-by={marketing_lbl}
                                    checked={marketing}
                                    on_checked_change={move |next: bool, _| marketing.set(next)}
                                />
                            </Field>

                            <view class="flex flex-row items-center gap-2 bg-transparent">
                                <Button
                                    aria:label="Toggle field errors"
                                    variant={ButtonVariant::Outline}
                                    size={ButtonSize::Sm}
                                    on:click={move || show_errors.set(!show_errors.get())}
                                >
                                    <text>{move || if show_errors.get() { "Hide Errors".to_owned() } else { "Show Errors".to_owned() }}</text>
                                </Button>
                                <Button
                                    aria:label="Fill valid account"
                                    variant={ButtonVariant::Secondary}
                                    size={ButtonSize::Sm}
                                    on:click={move || {
                                        username.set(String::from("zenui_dev"));
                                        email.set(String::from("dev@zenui.dev"));
                                    }}
                                >
                                    "Fill Valid"
                                </Button>
                            </view>
                        </FieldGroup>
                    </FieldSet>
                </CardContent>
            </Card>

            <Card>
                <CardHeader class="border-b">
                    <CardTitle>"Responsive Container Field & Selectable Choice Cards"</CardTitle>
                    <CardDescription>
                        "@container/field-group flips Responsive fields to horizontal at >= 448px; FieldLabel > Field cards suppress double focus rings."
                    </CardDescription>
                </CardHeader>
                <CardContent class="max-w-xl">
                    <FieldGroup>
                        <Field orientation={FieldOrientation::Responsive}>
                            <FieldContent>
                                <FieldTitle>"Workspace Region"</FieldTitle>
                                <FieldDescription>"Responsive row at desktop width, stacked on narrow containers."</FieldDescription>
                            </FieldContent>
                            <Input aria:label="Workspace Region" value="us-west-2" class="max-w-xs" />
                        </Field>

                        <FieldSet>
                            <FieldLegend variant={FieldLegendVariant::Label}>"Selectable Plan Cards"</FieldLegend>
                            <FieldLabel>
                                <Field orientation={FieldOrientation::Horizontal}>
                                    <FieldContent>
                                        <FieldTitle>"Pro Plan"</FieldTitle>
                                        <FieldDescription>"GPU-accelerated native desktop apps with unlimited seats."</FieldDescription>
                                    </FieldContent>
                                    <Checkbox
                                        aria:label="Pro Plan"
                                        checked={plan_pro}
                                        on_checked_change={move |next: bool, _| plan_pro.set(next)}
                                    />
                                </Field>
                            </FieldLabel>

                            <FieldLabel>
                                <Field orientation={FieldOrientation::Horizontal}>
                                    <FieldContent>
                                        <FieldTitle>"Enterprise Audit"</FieldTitle>
                                        <FieldDescription>"Dedicated compliance exports & hardware telemetry."</FieldDescription>
                                    </FieldContent>
                                    <Checkbox
                                        aria:label="Enterprise Audit"
                                        checked={plan_enterprise}
                                        on_checked_change={move |next: bool, _| plan_enterprise.set(next)}
                                    />
                                </Field>
                            </FieldLabel>

                            <FieldLabel>
                                <Field orientation={FieldOrientation::Horizontal} disabled={true}>
                                    <FieldContent>
                                        <FieldTitle>"Legacy Tier (Disabled)"</FieldTitle>
                                        <FieldDescription>"Disabled card suppresses hover highlight cleanly."</FieldDescription>
                                    </FieldContent>
                                    <Checkbox aria:label="Legacy Tier" checked={false} disabled={true} />
                                </Field>
                            </FieldLabel>
                        </FieldSet>
                    </FieldGroup>
                </CardContent>
            </Card>
        </GalleryPageScroll>
    }
}
