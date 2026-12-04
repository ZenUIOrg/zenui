//! `Separator` 的方向、语义角色与 1 逻辑点几何。

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::style::token::ColorToken;
use zenui::style::{AlignSelf, Color, StyleValue};
use zenui::ui::{Separator, SeparatorOptions, SeparatorOrientation};

use super::support::{snapshot, style};

#[test]
fn a_horizontal_separator_is_a_one_point_semantic_line() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Separator options={SeparatorOptions::default()} /> })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let separator = shaping(&presenting);
    assert_eq!(separator.semantics().role(), Some(Role::Separator));
    assert_eq!(
        separator.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_eq!(
        style(separator, Property::Height),
        Some(StyleValue::Length(px(1.0)))
    );
    assert_eq!(
        style(separator, Property::Width),
        Some(StyleValue::FullWidth),
        "the horizontal line spans its containing block"
    );
    assert_eq!(
        style(separator, Property::Background),
        Some(StyleValue::Color(Color::Token(ColorToken::Border)))
    );

    fn shaping(snapshot: &PresentationSnapshot) -> &SnapshotElement {
        snapshot
            .elements()
            .find(|element| element.semantics().role() == Some(Role::Separator))
            .expect("semantic separator")
    }
}

#[test]
fn a_vertical_separator_stretches_and_publishes_its_orientation() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-row">
                    <Separator
                        options={SeparatorOptions::default()
                            .orientation(SeparatorOrientation::Vertical)}
                    />
                </view>
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let separator = presenting
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Separator))
        .expect("separator");
    assert_eq!(
        separator.semantics().orientation(),
        Some(SnapshotOrientation::Vertical)
    );
    assert_eq!(
        style(separator, Property::Width),
        Some(StyleValue::Length(px(1.0)))
    );
    assert_eq!(
        style(separator, Property::AlignSelf),
        Some(StyleValue::AlignSelf(AlignSelf::Stretch)),
        "vertical separators track the row height instead of collapsing"
    );
}

#[test]
fn a_decorative_separator_is_skipped_by_the_accessible_tree() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Separator options={SeparatorOptions::default().decorative()} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let separator = presenting
        .elements()
        .find(|element| element.tag() == "view")
        .expect("decorative separator");
    assert_eq!(
        separator.semantics().role(),
        Some(Role::Spacer),
        "the layout placeholder role is skipped by the accessibility tree"
    );
    assert_eq!(separator.label(), None);
}
