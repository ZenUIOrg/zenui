//! `Skeleton` 的形状、尺寸覆盖、脉冲与无障碍跳过。

use zenui::prelude::*;
use zenui::style::cascade::BuiltinAnimationVal;
use zenui::ui::{Skeleton, SkeletonOptions, SkeletonShape};

use super::support::{animation, height, radius_px, snapshot, width};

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
        BuiltinAnimationVal::Pulse,
        "placeholders breathe by default"
    );
    assert_eq!(width(skeleton), Some(Length::percent(100.0)));
    assert_eq!(height(skeleton), Some(px(16.0)));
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
    assert_eq!(animation(root), BuiltinAnimationVal::Spin);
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
        BuiltinAnimationVal::None,
        "static placeholders opt out of the pulse"
    );
    assert_eq!(width(skeletons[0]), Some(px(32.0)));
    assert!(radius_px(skeletons[0]) >= 9999.0);
    assert_eq!(width(skeletons[1]), Some(Length::percent(50.0)));
    assert_eq!(height(skeletons[1]), Some(px(12.0)));
    assert_eq!(animation(skeletons[1]), BuiltinAnimationVal::Pulse);
}
