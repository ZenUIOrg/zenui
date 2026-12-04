//! `Link` 的文本动作语义、已访问/禁用外观与焦点行为。

use std::cell::Cell;
use std::rc::Rc;

use zenui::prelude::*;
use zenui::style::token::ColorToken;
use zenui::style::vocabulary::Role;
use zenui::style::{Color, Property, StyleOrigin, StyleValue};
use zenui::ui::{Button, ButtonOptions, Link, LinkOptions};

use super::support::{alt_key, click_pointer, label_id, repeat_key, snapshot};

fn counting_link(label: &'static str, options: LinkOptions) -> (Runtime, Rc<Cell<u32>>, NodeId) {
    let count = Rc::new(Cell::new(0u32));
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount({
            let count = Rc::clone(&count);
            move || {
                view! {
                    <Link
                        label={label}
                        on_click={move || count.set(count.get() + 1)}
                        options={options}
                    />
                }
            }
        })
        .expect("mount");
    let node = label_id(&runtime, label);
    (runtime, count, node)
}

#[test]
fn a_link_is_an_accessible_text_action_activated_by_every_path() {
    let (mut runtime, count, node) = counting_link("Docs", LinkOptions::default().access_key('d'));

    {
        let presenting = snapshot(&runtime);
        let link = presenting.find_label("Docs").expect("link");
        assert_eq!(link.tag(), "text");
        assert_eq!(link.semantics().role(), Some(Role::Link));
        assert_eq!(link.label(), Some("Docs"));
        assert!(link.semantics().focusable());
        assert!(link.semantics().has_action(SnapshotAction::Click));
        assert!(!link.semantics().has_action(SnapshotAction::Change));
        assert_eq!(link.toggle_state(), None);
        assert_eq!(link.access_key(), Some('d'));
    }

    click_pointer(&mut runtime, node, 0);
    assert_eq!(count.get(), 1);
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.tag),
        Some("text"),
        "pressing the link moves focus to it"
    );

    runtime.keydown_node(node, Key::Enter).expect("enter");
    runtime.keydown_node(node, Key::Space).expect("space");
    assert_eq!(count.get(), 3, "Enter and Space each activate once");

    repeat_key(&mut runtime, node, Key::Enter);
    assert_eq!(count.get(), 3, "key repeat does not activate");

    alt_key(&mut runtime, node, 'd');
    assert_eq!(count.get(), 4, "the declared mnemonic activates the link");
}

#[test]
fn a_disabled_link_leaves_the_focus_order_and_rejects_activation() {
    let (mut runtime, count, node) = counting_link(
        "Docs",
        LinkOptions::default().disabled(true).access_key('d'),
    );

    let presenting = snapshot(&runtime);
    let link = presenting.find_label("Docs").expect("link");
    assert!(link.disabled());
    assert_eq!(
        link.access_key(),
        Some('d'),
        "a disabled link still reports its declared mnemonic"
    );

    assert!(
        runtime.focus_node(node).is_err(),
        "disabled elements are not focusable"
    );
    let _ = runtime.click_node(node);
    runtime.keydown_node(node, Key::Enter).expect("enter");
    alt_key(&mut runtime, node, 'd');
    assert_eq!(count.get(), 0);
}

#[test]
fn visited_and_disabled_links_use_only_theme_tokens() {
    let color_of = |options: LinkOptions| {
        let (runtime, _count, _node) = counting_link("Docs", options);
        let presenting = snapshot(&runtime);
        let link = presenting.find_label("Docs").expect("link");
        link.styles()
            .iter()
            .find(|declaration| {
                declaration.origin() == StyleOrigin::Inline
                    && declaration.property() == Property::TextColor
            })
            .map(|declaration| declaration.value())
    };

    assert_eq!(
        color_of(LinkOptions::default()),
        Some(StyleValue::Color(Color::Token(ColorToken::Primary)))
    );
    assert_eq!(
        color_of(LinkOptions::default().visited(true)),
        Some(StyleValue::Color(Color::Token(ColorToken::MutedForeground)))
    );
    assert_eq!(
        color_of(LinkOptions::default().visited(true).disabled(true)),
        Some(StyleValue::Color(Color::Token(
            ColorToken::DisabledForeground
        ))),
        "disabled wins over visited"
    );
}

#[test]
fn a_link_never_traps_focus() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Link label="Docs" on_click={|| {}} options={LinkOptions::default()} />
                    <Button
                        label="Next"
                        on_click={|| {}}
                        options={ButtonOptions::default()}
                    />
                </view>
            }
        })
        .expect("mount");
    let link = label_id(&runtime, "Docs");

    runtime.focus_node(link).expect("focus the link");
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.label.clone()),
        Some(Some("Docs".to_owned()))
    );

    runtime.focus_next().expect("leave the link");
    assert_eq!(
        runtime
            .focused()
            .as_ref()
            .and_then(|focus| focus.label.clone()),
        Some("Next".to_owned()),
        "Tab order moves on instead of staying on the link"
    );

    runtime.focus_previous().expect("return to the link");
    assert_eq!(
        runtime.focused().as_ref().map(|focus| focus.tag),
        Some("text")
    );
}
