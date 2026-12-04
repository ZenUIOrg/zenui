//! `Kbd` 的按键拆分、角色、组合分隔符与挂载校验。

use zenui::prelude::*;
use zenui::presentation::{SnapshotElement, SnapshotNode};
use zenui::style::token::{ColorToken, TokenId};
use zenui::style::{Property, StyleValue};
use zenui::ui::{Kbd, KbdKeys};

use super::support::{snapshot, style};

fn key_texts(presenting: &zenui::presentation::PresentationSnapshot) -> Vec<String> {
    fn walk(node: &SnapshotNode, texts: &mut Vec<String>) {
        match node {
            SnapshotNode::Text(text) => texts.push(text.text().to_owned()),
            SnapshotNode::Element(element) => {
                for child in element.children() {
                    walk(child, texts);
                }
            }
        }
    }
    let root = presenting.elements().next().expect("root");
    let mut texts = Vec::new();
    for child in root.children() {
        walk(child, &mut texts);
    }
    texts
}

fn keycaps(presenting: &zenui::presentation::PresentationSnapshot) -> Vec<&SnapshotElement> {
    presenting
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Kbd))
        .collect()
}

#[test]
fn a_combo_splits_into_keycaps_with_decorative_plus_separators() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Kbd keys="Ctrl+Shift+P" /> })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let keys = keycaps(&presenting);
    assert_eq!(keys.len(), 3);
    assert_eq!(
        keys.iter().map(|key| key.text()).collect::<Vec<_>>(),
        vec!["Ctrl", "Shift", "P"]
    );
    assert!(
        keys.iter().all(|key| key.semantics().actions().is_empty()),
        "a keycap is display-only"
    );
    let texts = key_texts(&presenting);
    assert_eq!(texts.iter().filter(|text| *text == "+").count(), 2);
    assert_eq!(
        style(keys[0], Property::Background),
        Some(StyleValue::Token(TokenId::Color(ColorToken::Muted)))
    );
    assert_eq!(
        style(keys[0], Property::TextColor),
        Some(StyleValue::Token(TokenId::Color(ColorToken::Foreground)))
    );
}

#[test]
fn explicit_keys_allow_a_literal_plus_key() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Kbd keys={KbdKeys::keys(["+", "A"])} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let keys = keycaps(&presenting);
    assert_eq!(
        keys.iter().map(|key| key.text()).collect::<Vec<_>>(),
        vec!["+", "A"]
    );
}

#[test]
fn empty_and_blank_keys_are_rejected() {
    for keys in [
        KbdKeys::keys(Vec::<String>::new()),
        KbdKeys::combo("Ctrl++P"),
    ] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(move || {
                view! {
                    <Kbd keys={keys.clone()} />
                }
            })
            .expect_err("invalid keys");
        assert!(matches!(error, MountError::Component("Kbd")), "{error:?}");
    }
}

#[test]
fn a_blank_single_key_is_rejected() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| view! { <Kbd keys="   " /> })
        .expect_err("blank key");
    assert!(matches!(error, MountError::Component("Kbd")), "{error:?}");
}
