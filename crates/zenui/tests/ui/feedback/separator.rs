//! `Separator` 的方向、语义角色与 1 逻辑点几何。

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::style::cascade::AlignVal;
use zenui::style::token::ColorToken;
use zenui::ui::{Separator, SeparatorOptions, SeparatorOrientation};

use super::support::{bg, height, resolved, snapshot, width};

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
    assert_eq!(height(separator), Some(px(1.0)));
    assert_eq!(
        width(separator),
        Some(Length::percent(100.0)),
        "the horizontal line spans its containing block"
    );
    assert_eq!(
        bg(separator),
        crate::cascade_probe::token_rgba(ColorToken::Border)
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
    assert_eq!(width(separator), Some(px(1.0)));
    assert_eq!(
        resolved(separator).layout.align_self,
        AlignVal::Stretch,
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
