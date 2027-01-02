//! `zenui::shadcn` 展示与结构原语家族（Card、Badge、Alert、Kbd/KbdGroup、Label、
//! Skeleton、Spinner）经公开 facade 路径的契约测试。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::shadcn::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, Badge, BadgeVariant, Button,
    Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardSize, CardTitle,
    Kbd, KbdGroup, Label, Skeleton, Spinner, badge_variants_part,
};
use zenui::style::cascade::BuiltinAnimationVal;

use super::support::{animation, element, snapshot, width};

fn attr_text<'a>(el: &'a SnapshotElement, name: &str) -> Option<&'a str> {
    el.attr(name).and_then(SnapshotAttr::as_text)
}

fn attr_icon(el: &SnapshotElement, name: &str) -> Option<IconGlyph> {
    el.attr(name).and_then(SnapshotAttr::as_icon)
}

#[test]
fn card_publishes_all_seven_slots_sizes_and_polymorphic_render() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-col gap-4">
                    <Card aria:label="DefaultCard">
                        <CardHeader aria:label="Header" class="border-b">
                            <CardTitle aria:label="Title">"Billing"</CardTitle>
                            <CardDescription aria:label="Desc">"Manage invoices."</CardDescription>
                            <CardAction aria:label="Action">
                                <Button>"Edit"</Button>
                            </CardAction>
                        </CardHeader>
                        <CardContent aria:label="Content">"Plan: Pro"</CardContent>
                        <CardFooter aria:label="Footer">"Active"</CardFooter>
                    </Card>

                    <Card
                        aria:label="CompactCard"
                        size={CardSize::Sm}
                        class="w-80"
                        render={|part| view! { <view data:custom="yes" part={part} /> }}
                    >
                        <CardContent>"Compact body"</CardContent>
                    </Card>
                </view>
            }
        })
        .expect("mount cards");

    let snap = snapshot(&runtime);
    let default_card = element(&snap, "DefaultCard");
    assert_eq!(attr_text(default_card, "data-slot"), Some("card"));
    assert_eq!(attr_text(default_card, "data-size"), Some("default"));
    assert_eq!(
        attr_text(element(&snap, "Header"), "data-slot"),
        Some("card-header")
    );
    assert_eq!(
        attr_text(element(&snap, "Title"), "data-slot"),
        Some("card-title")
    );
    assert_eq!(
        attr_text(element(&snap, "Desc"), "data-slot"),
        Some("card-description")
    );
    assert_eq!(
        attr_text(element(&snap, "Action"), "data-slot"),
        Some("card-action")
    );
    assert_eq!(
        attr_text(element(&snap, "Content"), "data-slot"),
        Some("card-content")
    );
    assert_eq!(
        attr_text(element(&snap, "Footer"), "data-slot"),
        Some("card-footer")
    );

    let compact = element(&snap, "CompactCard");
    assert_eq!(attr_text(compact, "data-slot"), Some("card"));
    assert_eq!(attr_text(compact, "data-size"), Some("sm"));
    assert_eq!(attr_text(compact, "data-custom"), Some("yes"));
    assert_eq!(width(compact), Some(px(320.0)));
}

#[test]
fn badge_supports_all_six_variants_polymorphic_link_render_and_direct_part() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let clicks = Rc::new(Cell::new(0u32));
    let clicks_a = Rc::clone(&clicks);
    let clicks_b = Rc::clone(&clicks);
    runtime
        .mount(move || {
            let clicks_a = Rc::clone(&clicks_a);
            let clicks_b = Rc::clone(&clicks_b);
            view! {
                <view class="flex flex-row gap-2">
                    <Badge aria:label="BDefault" variant={BadgeVariant::Default}>"Default"</Badge>
                    <Badge aria:label="BSecondary" variant={BadgeVariant::Secondary}>"Secondary"</Badge>
                    <Badge aria:label="BDestructive" variant={BadgeVariant::Destructive} aria:invalid={true}>"Err"</Badge>
                    <Badge aria:label="BOutline" variant={BadgeVariant::Outline}>"Outline"</Badge>
                    <Badge aria:label="BGhost" variant={BadgeVariant::Ghost}>"Ghost"</Badge>
                    <Badge
                        aria:label="BPolyLink"
                        variant={BadgeVariant::Link}
                        on:click={move || clicks_a.set(clicks_a.get() + 1)}
                        render={|part| view! { <text role="link" tab-index={0} part={part} /> }}
                    >
                        "Docs"
                    </Badge>
                    <text
                        aria:label="BDirectPart"
                        role="link"
                        tab-index={0}
                        part={badge_variants_part(BadgeVariant::Outline)}
                        on:click={move || clicks_b.set(clicks_b.get() + 1)}
                    >
                        "Direct"
                    </text>
                </view>
            }
        })
        .expect("mount badges");

    let snap = snapshot(&runtime);
    for (label, expected_variant) in [
        ("BDefault", "default"),
        ("BSecondary", "secondary"),
        ("BDestructive", "destructive"),
        ("BOutline", "outline"),
        ("BGhost", "ghost"),
        ("BPolyLink", "link"),
        ("BDirectPart", "outline"),
    ] {
        let el = element(&snap, label);
        assert_eq!(attr_text(el, "data-slot"), Some("badge"));
        assert_eq!(attr_text(el, "data-variant"), Some(expected_variant));
    }

    let destructive = element(&snap, "BDestructive");
    assert_eq!(
        destructive.semantics().state(SnapshotState::Invalid),
        Some(true)
    );

    let poly_link = element(&snap, "BPolyLink");
    assert_eq!(poly_link.tag(), "text");
    assert_eq!(poly_link.semantics().role(), Some(Role::Link));

    runtime.click_label("BPolyLink").expect("click poly link");
    runtime
        .click_label("BDirectPart")
        .expect("click direct part");
    assert_eq!(clicks.get(), 2);
}

#[test]
fn alert_publishes_assertive_role_variants_slots_and_action() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let retried = Rc::new(Cell::new(0u32));
    let retried_cb = Rc::clone(&retried);
    runtime
        .mount(move || {
            let retried_cb = Rc::clone(&retried_cb);
            view! {
                <view class="flex flex-col gap-3">
                    <Alert aria:label="DefaultAlert">
                        <icon glyph={zenui::icons::INFO} />
                        <AlertTitle aria:label="ATitle">"Heads up"</AlertTitle>
                        <AlertDescription aria:label="ADesc">"System updated."</AlertDescription>
                    </Alert>
                    <Alert aria:label="DestructiveAlert" variant={AlertVariant::Destructive}>
                        <icon glyph={zenui::icons::CIRCLE_ALERT} />
                        <AlertTitle>"Sync failed"</AlertTitle>
                        <AlertDescription>"Retry when online."</AlertDescription>
                        <AlertAction aria:label="AAction">
                            <Button aria:label="RetryBtn" on:click={move || retried_cb.set(retried_cb.get() + 1)}>
                                "Retry"
                            </Button>
                        </AlertAction>
                    </Alert>
                </view>
            }
        })
        .expect("mount alerts");

    let snap = snapshot(&runtime);
    let default_alert = element(&snap, "DefaultAlert");
    assert_eq!(default_alert.semantics().role(), Some(Role::Alert));
    assert_eq!(attr_text(default_alert, "data-slot"), Some("alert"));
    assert_eq!(attr_text(default_alert, "data-variant"), Some("default"));
    assert_eq!(
        attr_text(element(&snap, "ATitle"), "data-slot"),
        Some("alert-title")
    );
    assert_eq!(
        attr_text(element(&snap, "ADesc"), "data-slot"),
        Some("alert-description")
    );

    let destructive = element(&snap, "DestructiveAlert");
    assert_eq!(destructive.semantics().role(), Some(Role::Alert));
    assert_eq!(attr_text(destructive, "data-variant"), Some("destructive"));
    assert_eq!(
        attr_text(element(&snap, "AAction"), "data-slot"),
        Some("alert-action")
    );

    runtime.click_label("RetryBtn").expect("click retry");
    assert_eq!(retried.get(), 1);
}

#[test]
fn kbd_label_skeleton_and_spinner_publish_roles_animations_and_overrides() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let label_ref = element_ref();
            view! {
                <view class="flex flex-col gap-3">
                    <KbdGroup aria:label="ShortcutGroup">
                        <Kbd aria:label="KeyCtrl">"Ctrl"</Kbd>
                        <Kbd aria:label="KeyK">"K"</Kbd>
                    </KbdGroup>

                    <Label ref={label_ref} aria:label="EmailLabel">"Email"</Label>
                    <text-input labelled-by={label_ref} />

                    <Skeleton aria:label="PulseSkel" class="h-4 w-48" />
                    <Skeleton aria:label="StaticSkel" class="h-4 w-32 animate-none" />

                    <Spinner />
                    <Spinner aria:label="SavingSpinner" class="size-6" />
                    <Spinner aria:label="HiddenSpinner" aria:hidden={true} />
                    <Spinner
                        aria:label="CustomSpinner"
                        render={|part| view! { <icon glyph={zenui::icons::LOADER} part={part} /> }}
                    />
                </view>
            }
        })
        .expect("mount kbd/label/skeleton/spinner");

    let snap = snapshot(&runtime);

    let group = element(&snap, "ShortcutGroup");
    assert_eq!(attr_text(group, "data-slot"), Some("kbd-group"));
    let ctrl = element(&snap, "KeyCtrl");
    assert_eq!(ctrl.semantics().role(), Some(Role::Kbd));
    assert_eq!(attr_text(ctrl, "data-slot"), Some("kbd"));

    let label = element(&snap, "EmailLabel");
    assert_eq!(attr_text(label, "data-slot"), Some("label"));

    let pulse_skel = element(&snap, "PulseSkel");
    assert_eq!(attr_text(pulse_skel, "data-slot"), Some("skeleton"));
    assert_eq!(pulse_skel.semantics().role(), Some(Role::Spacer));
    assert_eq!(
        pulse_skel.semantics().state(SnapshotState::AriaHidden),
        Some(true)
    );
    assert_eq!(animation(pulse_skel), BuiltinAnimationVal::Pulse);
    assert_eq!(width(pulse_skel), Some(px(192.0)));

    let static_skel = element(&snap, "StaticSkel");
    assert_eq!(animation(static_skel), BuiltinAnimationVal::None);

    let default_spinner = element(&snap, "Loading");
    assert_eq!(default_spinner.tag(), "icon");
    assert_eq!(
        attr_icon(default_spinner, "glyph"),
        Some(zenui::icons::LOADER_2)
    );
    assert_eq!(attr_text(default_spinner, "data-slot"), Some("spinner"));
    assert_eq!(default_spinner.semantics().role(), Some(Role::Status));
    assert_eq!(animation(default_spinner), BuiltinAnimationVal::Spin);
    assert_eq!(width(default_spinner), Some(px(16.0)));

    let saving_spinner = element(&snap, "SavingSpinner");
    assert_eq!(saving_spinner.semantics().role(), Some(Role::Status));
    assert_eq!(width(saving_spinner), Some(px(24.0)));

    let hidden_spinner = element(&snap, "HiddenSpinner");
    assert_eq!(
        hidden_spinner.semantics().state(SnapshotState::AriaHidden),
        Some(true)
    );

    let custom_spinner = element(&snap, "CustomSpinner");
    assert_eq!(
        attr_icon(custom_spinner, "glyph"),
        Some(zenui::icons::LOADER)
    );
    assert_eq!(attr_text(custom_spinner, "data-slot"), Some("spinner"));
    assert_eq!(custom_spinner.semantics().role(), Some(Role::Status));
}
