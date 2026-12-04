//! `Alert` 的变体角色、唯一实时区域、可选图标与关闭动作。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::presentation::{NodeId, SnapshotElement, SnapshotNode};
use zenui::style::token::ColorToken;
use zenui::style::{Color, Property, StyleValue};
use zenui::ui::{Alert, AlertOptions, AlertVariant};

use super::support::{label_id, snapshot, style};

fn subtree_text(element: &SnapshotElement) -> String {
    fn walk(node: &SnapshotNode, text: &mut String) {
        match node {
            SnapshotNode::Text(value) => text.push_str(value.text()),
            SnapshotNode::Element(element) => {
                for child in element.children() {
                    walk(child, text);
                }
            }
        }
    }
    let mut text = String::new();
    for child in element.children() {
        walk(child, &mut text);
        text.push(' ');
    }
    text.trim().to_owned()
}

fn only_live_region(runtime: &Runtime) -> NodeId {
    let presenting = snapshot(runtime);
    let regions: Vec<_> = presenting
        .elements()
        .filter(|element| matches!(element.semantics().role(), Some(Role::Status | Role::Alert)))
        .collect();
    assert_eq!(regions.len(), 1, "one alert owns exactly one live region");
    regions[0].id()
}

#[test]
fn variants_pick_the_live_region_role_and_the_accent_token() {
    for (variant, expected_role, token) in [
        (AlertVariant::Info, Role::Status, ColorToken::Info),
        (AlertVariant::Success, Role::Status, ColorToken::Success),
        (AlertVariant::Warning, Role::Status, ColorToken::Warning),
        (AlertVariant::Error, Role::Alert, ColorToken::Destructive),
    ] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                view! {
                    <Alert
                        title="Sync finished"
                        description="All changes are local."
                        options={AlertOptions::new().variant(variant)}
                    />
                }
            })
            .expect("mount");
        let presenting = snapshot(&runtime);
        let region = only_live_region(&runtime);
        let region = presenting.node(region).expect("live region");
        assert_eq!(
            region.semantics().role(),
            Some(expected_role),
            "{variant:?}"
        );

        let accent = presenting
            .elements()
            .find(|element| {
                matches!(
                    style(element, Property::Background),
                    Some(StyleValue::Color(Color::Token(
                        ColorToken::Info
                            | ColorToken::Success
                            | ColorToken::Warning
                            | ColorToken::Destructive
                    )))
                )
            })
            .expect("accent bar");
        assert_eq!(
            style(accent, Property::Background),
            Some(StyleValue::Color(Color::Token(token))),
            "{variant:?}"
        );
    }
}

#[test]
fn the_content_region_carries_the_title_and_description_text() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Alert
                    title="Saved"
                    description="The draft is on disk."
                    options={AlertOptions::default().variant(AlertVariant::Success)}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let region = presenting
        .node(only_live_region(&runtime))
        .expect("live region");
    let text = subtree_text(region);
    assert!(text.contains("Saved"), "{text}");
    assert!(text.contains("The draft is on disk."), "{text}");
}

#[test]
fn the_dismiss_button_is_outside_the_live_region_and_fires_once() {
    let clicks = Rc::new(Cell::new(0_u32));
    let kept = Rc::clone(&clicks);
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            let clicks = Rc::clone(&kept);
            view! {
                <Alert
                    title="Update available"
                    description=""
                    options={AlertOptions::default()
                        .variant(AlertVariant::Warning)
                        .on_dismiss(move || clicks.set(clicks.get() + 1))}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let dismiss = presenting.find_label("Dismiss alert").expect("dismiss");
    assert_eq!(dismiss.tag(), "button");
    let region = only_live_region(&runtime);
    assert_ne!(region, dismiss.id(), "the button is not inside the region");
    let region = presenting.node(region).expect("region");
    let text = subtree_text(region);
    assert_eq!(text, "Update available");
    assert!(
        !text.contains("Dismiss"),
        "the live region text never includes the action name"
    );

    runtime
        .click_node(label_id(&runtime, "Dismiss alert"))
        .expect("dismiss");
    assert_eq!(clicks.get(), 1);
}

#[test]
fn without_a_handler_there_is_no_dismiss_button() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Alert title="Heads up" description="" options={AlertOptions::default()} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    assert!(presenting.find_label("Dismiss alert").is_none());
}

#[test]
fn an_optional_icon_is_decorative_and_tokenized() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Alert
                    title="Battery low"
                    description=""
                    options={AlertOptions::default()
                        .variant(AlertVariant::Warning)
                        .icon("x")}
                />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let icon = presenting
        .elements()
        .find(|element| element.tag() == "icon")
        .expect("icon");
    assert_eq!(icon.label(), None, "the icon is decorative");
    assert_eq!(
        style(icon, Property::TextColor),
        Some(StyleValue::Color(Color::Token(ColorToken::Warning)))
    );
}

#[test]
fn blank_titles_labels_and_icons_are_rejected() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Alert title="  " description="" options={AlertOptions::default()} />
            }
        })
        .expect_err("blank title");
    assert!(matches!(error, MountError::Component("Alert")), "{error:?}");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Alert
                    title="Saved"
                    description=""
                    options={AlertOptions::default().dismiss_label("  ")}
                />
            }
        })
        .expect_err("blank dismiss label");
    assert!(matches!(error, MountError::Component("Alert")), "{error:?}");

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Alert
                    title="Saved"
                    description=""
                    options={AlertOptions::default().icon(" ")}
                />
            }
        })
        .expect_err("blank icon");
    assert!(matches!(error, MountError::Component("Alert")), "{error:?}");
}
