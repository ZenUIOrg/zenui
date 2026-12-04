//! `Badge` 的计数上限、文本/点形状、名称与色调。

use zenui::prelude::*;
use zenui::style::token::{ColorToken, TokenId};
use zenui::ui::{Badge, BadgeContent, BadgeOptions, BadgeTone};

use super::support::{children, direct_text, element, snapshot, style};

#[test]
fn a_count_badge_caps_the_visible_text_and_keeps_a_short_name() {
    for (count, expected) in [(0, "0"), (5, "5"), (99, "99"), (100, "99+"), (1000, "99+")] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                view! {
                    <Badge content={BadgeContent::count(count)} options={BadgeOptions::default()} />
                }
            })
            .expect("mount");
        let presenting = snapshot(&runtime);
        let badge = presenting
            .elements()
            .find(|element| element.tag() == "view")
            .expect("badge");
        assert_eq!(direct_text(badge).as_deref(), Some(expected));
        assert_eq!(
            badge.label(),
            None,
            "the visible text is the accessible name source"
        );
    }
}

#[test]
fn a_custom_max_changes_the_cap_and_a_label_overrides_the_name() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Badge
                    content={BadgeContent::count(7)}
                    options={BadgeOptions::default().max(5).label("7 unread messages")}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let badge = element(&presenting, "7 unread messages");
    assert_eq!(direct_text(badge).as_deref(), Some("5+"));
    assert_eq!(badge.label(), Some("7 unread messages"));
}

#[test]
fn a_text_badge_renders_its_text_and_a_dot_has_no_content() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Badge content="New" options={BadgeOptions::default()} />
                    <Badge
                        content={BadgeContent::dot()}
                        options={BadgeOptions::default()
                            .tone(BadgeTone::Danger)
                            .label("3 notifications")}
                    />
                </view>
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let text = presenting
        .elements()
        .find(|element| direct_text(element).as_deref() == Some("New"))
        .expect("text badge");
    assert_eq!(direct_text(text).as_deref(), Some("New"));
    assert_eq!(
        style(text, Property::Background),
        Some(StyleValue::Token(TokenId::Color(ColorToken::Primary)))
    );

    let dot = element(&presenting, "3 notifications");
    assert!(children(dot).is_empty());
    assert_eq!(
        style(dot, Property::Background),
        Some(StyleValue::Token(TokenId::Color(ColorToken::Destructive)))
    );
    assert_eq!(
        style(dot, Property::Width),
        Some(StyleValue::Token(TokenId::Spacing(
            zenui::style::token::SpacingToken::Step2
        )))
    );
}

/// 组件内部持有计数 signal，并用按钮在 turn 内推进它。
#[component]
fn LiveBadge() -> MountResult<MountPlan> {
    let count = signal(2_u32);
    view! {
        <view>
            <Badge content={BadgeContent::count(count)} options={BadgeOptions::default()} />
            <button aria:label="bump" on:click={move || count.set(120)}>"b"</button>
        </view>
    }
}

#[test]
fn a_reactive_count_updates_the_visible_cap_text() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <LiveBadge /> }).expect("mount");
    let presenting = snapshot(&runtime);
    let badge = presenting
        .elements()
        .find(|element| direct_text(element).as_deref() == Some("2"))
        .expect("initial count");
    assert_eq!(direct_text(badge).as_deref(), Some("2"));

    let button = super::support::label_id(&runtime, "bump");
    runtime.click_node(button).expect("bump");
    let presenting = snapshot(&runtime);
    let badge = presenting
        .elements()
        .find(|element| element.tag() == "view" && direct_text(element).is_some())
        .expect("badge");
    assert_eq!(direct_text(badge).as_deref(), Some("99+"));
}

#[test]
fn a_dot_without_a_name_and_a_zero_max_are_rejected() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! { <Badge content={BadgeContent::dot()} options={BadgeOptions::default()} /> }
        })
        .expect_err("an unnamed dot is not a usable control");
    assert!(matches!(error, MountError::Component("Badge")), "{error:?}");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Badge
                    content={BadgeContent::count(3)}
                    options={BadgeOptions::default().max(0)}
                />
            }
        })
        .expect_err("a zero maximum cannot cap anything");
    assert!(matches!(error, MountError::Component("Badge")), "{error:?}");
}
