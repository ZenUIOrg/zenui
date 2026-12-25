//! `Separator` 的无样式原语契约（`zenui::ui::Separator`）与 nova 皮肤契约（`zenui::shadcn::Separator`）。

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::shadcn::Separator as ShadcnSeparator;
use zenui::style::cascade::AlignVal;
use zenui::style::token::ColorToken;
use zenui::ui::{Separator as UiSeparator, SeparatorOrientation};

use super::support::{bg, height, resolved, snapshot, width};

#[test]
fn unstyled_separator_publishes_role_orientation_decorative_and_zero_visual_styles() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-col">
                    <UiSeparator aria:label="UiHoriz" />
                    <UiSeparator
                        aria:label="UiVert"
                        orientation={SeparatorOrientation::Vertical}
                    />
                    <UiSeparator aria:label="UiDecor" decorative={true} />
                    <UiSeparator
                        aria:label="UiCustom"
                        orientation={SeparatorOrientation::Vertical}
                        render={|part| view! { <view data:custom="1" part={part} /> }}
                    />
                </view>
            }
        })
        .expect("mount unstyled separators");
    let snap = snapshot(&runtime);

    let horiz = snap.find_label("UiHoriz").expect("UiHoriz");
    assert_eq!(horiz.semantics().role(), Some(Role::Separator));
    assert_eq!(
        horiz.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_eq!(
        horiz
            .attr("data-orientation")
            .and_then(SnapshotAttr::as_text),
        Some("horizontal")
    );
    assert!(
        horiz.style_set().is_empty(),
        "unstyled ui::Separator must carry zero visual styles"
    );

    let vert = snap.find_label("UiVert").expect("UiVert");
    assert_eq!(vert.semantics().role(), Some(Role::Separator));
    assert_eq!(
        vert.semantics().orientation(),
        Some(SnapshotOrientation::Vertical)
    );
    assert_eq!(
        vert.attr("data-orientation")
            .and_then(SnapshotAttr::as_text),
        Some("vertical")
    );
    assert!(vert.style_set().is_empty());

    let decor = snap.find_label("UiDecor").expect("UiDecor");
    assert_eq!(
        decor.semantics().role(),
        Some(Role::Spacer),
        "decorative separator uses spacer role so accessibility tree skips it"
    );
    assert_eq!(decor.semantics().orientation(), None);

    let custom = snap.find_label("UiCustom").expect("UiCustom");
    assert_eq!(
        custom.attr("data-custom").and_then(SnapshotAttr::as_text),
        Some("1")
    );
    assert_eq!(custom.semantics().role(), Some(Role::Separator));
}

#[test]
fn shadcn_separator_is_a_one_pixel_semantic_line_and_supports_vertical_and_decorative() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-row">
                    <ShadcnSeparator aria:label="SkinHoriz" />
                    <ShadcnSeparator
                        aria:label="SkinVert"
                        orientation={SeparatorOrientation::Vertical}
                    />
                    <ShadcnSeparator aria:label="SkinDecor" decorative={true} />
                </view>
            }
        })
        .expect("mount shadcn separators");
    let snap = snapshot(&runtime);

    let horiz = snap.find_label("SkinHoriz").expect("SkinHoriz");
    assert_eq!(horiz.semantics().role(), Some(Role::Separator));
    assert_eq!(
        horiz.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
    assert_eq!(
        horiz.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("separator")
    );
    assert_eq!(height(horiz), Some(px(1.0)));
    assert_eq!(width(horiz), Some(Length::percent(100.0)));
    assert_eq!(
        bg(horiz),
        crate::cascade_probe::token_rgba(ColorToken::Border)
    );

    let vert = snap.find_label("SkinVert").expect("SkinVert");
    assert_eq!(
        vert.semantics().orientation(),
        Some(SnapshotOrientation::Vertical)
    );
    assert_eq!(width(vert), Some(px(1.0)));
    assert_eq!(
        resolved(vert).layout.align_self,
        AlignVal::Stretch,
        "vertical separators stretch along the cross axis"
    );

    let decor = snap.find_label("SkinDecor").expect("SkinDecor");
    assert_eq!(decor.semantics().role(), Some(Role::Spacer));
    assert_eq!(
        decor.attr("data-slot").and_then(SnapshotAttr::as_text),
        Some("separator")
    );
}
