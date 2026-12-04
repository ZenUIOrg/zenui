//! `Skeleton` 的形状、尺寸覆盖、脉冲与无障碍跳过。

use zenui::prelude::*;
use zenui::style::LoopAnimation;
use zenui::style::token::TokenId;
use zenui::ui::{Skeleton, SkeletonOptions, SkeletonShape};

use super::support::{animation, snapshot, style, width};

#[test]
fn a_text_skeleton_is_a_skipped_pulsing_placeholder() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| view! { <Skeleton options={SkeletonOptions::default()} /> })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let skeleton = presenting
        .elements()
        .find(|element| element.semantics().role() == Some(Role::Spacer))
        .expect("skeleton");
    assert_eq!(skeleton.semantics().role(), Some(Role::Spacer));
    assert_eq!(
        animation(skeleton),
        Some(LoopAnimation::Pulse),
        "placeholders breathe by default"
    );
    assert_eq!(
        style(skeleton, Property::Width),
        Some(StyleValue::FullWidth)
    );
    assert_eq!(
        style(skeleton, Property::Height),
        Some(StyleValue::Token(TokenId::Spacing(
            zenui::style::token::SpacingToken::Step4
        )))
    );
    assert!(skeleton.semantics().actions().is_empty());
}

#[test]
fn the_view_macro_lowers_loop_animation_classes() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view class="animate-spin" />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let root = presenting.elements().next().expect("view");
    assert_eq!(animation(root), Some(LoopAnimation::Spin));
}

#[test]
fn shape_and_static_mode_change_the_geometry_and_motion() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Skeleton
                        options={SkeletonOptions::default()
                            .shape(SkeletonShape::Circle)
                            .static_placeholder()}
                    />
                    <Skeleton
                        options={SkeletonOptions::default()
                            .shape(SkeletonShape::Rectangle)
                            .width(Length::percent(50.0))
                            .height(px(12.0))}
                    />
                </view>
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let skeletons = presenting
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Spacer))
        .collect::<Vec<_>>();
    assert_eq!(skeletons.len(), 2);
    assert_eq!(
        animation(skeletons[0]),
        Some(LoopAnimation::None),
        "static placeholders opt out of the pulse"
    );
    assert_eq!(
        style(skeletons[0], Property::Width),
        Some(StyleValue::Token(TokenId::Spacing(
            zenui::style::token::SpacingToken::Step8
        )))
    );
    assert_eq!(
        style(skeletons[0], Property::Radius),
        Some(StyleValue::Token(TokenId::Radius(
            zenui::style::token::RadiusToken::Full
        )))
    );
    assert_eq!(width(skeletons[1]), Some(Length::percent(50.0)));
    assert_eq!(
        style(skeletons[1], Property::Height),
        Some(StyleValue::Length(px(12.0)))
    );
    assert_eq!(animation(skeletons[1]), Some(LoopAnimation::Pulse));
}
