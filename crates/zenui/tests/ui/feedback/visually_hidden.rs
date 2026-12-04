//! `VisuallyHidden` 的裁切、透明与文本保留。

use zenui::prelude::*;
use zenui::style::token::{SpacingToken, TokenId};
use zenui::style::{Overflow, Position, Property, StyleValue};
use zenui::ui::VisuallyHidden;

use super::support::{snapshot, style};

#[test]
fn the_text_stays_in_the_tree_but_the_container_is_clipped_and_transparent() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <VisuallyHidden text="Screen reader only" /> })
        .expect("mount");
    let presenting = snapshot(&runtime);
    assert_eq!(runtime.texts(), vec!["Screen reader only"]);
    let container = presenting
        .elements()
        .find(|element| {
            style(element, Property::Position) == Some(StyleValue::Position(Position::Absolute))
        })
        .expect("the hidden container");
    assert_eq!(
        style(container, Property::Width),
        Some(StyleValue::Token(TokenId::Spacing(SpacingToken::Step1)))
    );
    assert_eq!(
        style(container, Property::Height),
        Some(StyleValue::Token(TokenId::Spacing(SpacingToken::Step1)))
    );
    assert_eq!(
        style(container, Property::Opacity),
        Some(StyleValue::Opacity(0))
    );
    assert_eq!(
        style(container, Property::OverflowX),
        Some(StyleValue::Overflow(Overflow::Hidden))
    );
    assert_eq!(
        style(container, Property::OverflowY),
        Some(StyleValue::Overflow(Overflow::Hidden))
    );
    assert!(
        !container.semantics().focusable(),
        "the hidden text never enters the Tab order"
    );
}

#[test]
fn blank_hidden_text_is_rejected() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| view! { <VisuallyHidden text="   " /> })
        .expect_err("blank text");
    assert!(
        matches!(error, MountError::Component("VisuallyHidden")),
        "{error:?}"
    );
}
