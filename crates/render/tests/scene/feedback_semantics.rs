//! 验收：反馈与展示组件经场景派生的中立辅助功能树。
//!
//! 组件只发布快照语义；`accessibility::build` 从同一份快照与场景派生
//! ProgressBar/RangeValue、Separator/方向、Image 名称与装饰性跳过。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::ui::{
    Avatar, AvatarOptions, Badge, BadgeContent, BadgeOptions, Progress, ProgressOptions, Separator,
    SeparatorOptions, SeparatorOrientation, Skeleton, SkeletonOptions, Spinner, SpinnerOptions,
};
use zenui_render::{
    InteractionPaths, Scene, SceneCache, SceneEnv, Viewport, accessibility,
    accessibility::ControlType,
};

fn viewport() -> Viewport {
    Viewport::new(400.0, 300.0, 1.0).expect("viewport")
}

#[test]
fn feedback_components_publish_named_controls_and_skip_decoration() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <view>
                    <Progress
                        label="Upload"
                        value={42.0}
                        options={ProgressOptions::default().show_value(true)}
                    />
                    <Spinner label="Loading" options={SpinnerOptions::default()} />
                    <Spinner label="" options={SpinnerOptions::default().decorative()} />
                    <Separator
                        options={SeparatorOptions::default()
                            .orientation(SeparatorOrientation::Vertical)}
                    />
                    <Separator options={SeparatorOptions::default().decorative()} />
                    <Avatar name="Ada Lovelace" options={AvatarOptions::default()} />
                    <Skeleton options={SkeletonOptions::default()} />
                    <Badge
                        content={BadgeContent::count(3)}
                        options={BadgeOptions::default().label("3 unread")}
                    />
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let mut cache = SceneCache::new();
    let scene = Scene::build_cached(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let tree = accessibility::build(&snapshot, &scene, "Feedback", true);

    let progress_bars = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::ProgressBar)
        .collect::<Vec<_>>();
    assert_eq!(
        progress_bars.len(),
        2,
        "the determinate bar and the named spinner are progress bars"
    );
    let upload = tree.find_name("Upload").expect("progress name");
    assert_eq!(upload.control_type(), ControlType::ProgressBar);
    let range = upload.range_value().expect("determinate range");
    assert_eq!(range.value(), 42.0);
    assert_eq!(range.min(), 0.0);
    assert_eq!(range.max(), 100.0);
    assert!(
        range.read_only(),
        "progress has no input action, so the range is read-only"
    );
    let spinner = tree.find_name("Loading").expect("spinner name");
    assert_eq!(spinner.control_type(), ControlType::ProgressBar);
    assert_eq!(
        spinner.range_value(),
        None,
        "an indeterminate spinner has no range"
    );

    let separators = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::Separator)
        .collect::<Vec<_>>();
    assert_eq!(separators.len(), 1, "the decorative separator is skipped");
    assert_eq!(
        separators[0].orientation(),
        Some(SnapshotOrientation::Vertical)
    );

    let images = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::Image)
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 1, "the inner image leaf stays decorative");
    assert_eq!(images[0].name(), "Ada Lovelace");

    assert!(
        tree.iter().all(|node| node.role() != Some(Role::Spacer)),
        "spacers are the unconditional-aria-hidden mechanism for skeletons and decorative separators"
    );
    assert!(tree.find_name("3 unread").is_some(), "badge names survive");
    let percentage = tree.find_name("42%").expect("visible percentage text");
    assert_ne!(
        percentage.node_id(),
        upload.node_id(),
        "the visible percentage is a separate text node, not the bar's name"
    );
}
