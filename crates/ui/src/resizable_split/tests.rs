//! `ResizableSplit` 挂载计划的单元测试：语义、方向与选项校验。

#![allow(unused_braces)]

use zenui_presentation::{SnapshotAction, SnapshotNode, SnapshotOrientation};
use zenui_runtime::{MountPlan, MountResult, Runtime};
use zenui_style::vocabulary::Role;
use zenui_style::{Direction, Length};
use zenui_view::text_static;

use super::{ResizableSplit, SplitOptions, SplitOrientation, SplitRatio};

const LABEL: &str = "Resize panes";

fn text_children(value: &'static str) -> impl Fn() -> MountResult<MountPlan> {
    move || Ok(MountPlan::new(vec![text_static(value)]))
}

fn split(ratio: SplitRatio, options: SplitOptions) -> Runtime {
    let mut runtime = Runtime::new();
    runtime
        .mount(move || {
            ResizableSplit::builder()
                .label(LABEL)
                .ratio(ratio)
                .start(text_children("start"))
                .end(text_children("end"))
                .on_change(|_ratio: f32| {})
                .on_change_end(|_ratio: f32| {})
                .options(options)
                .mount()
        })
        .expect("mount split");
    runtime
}

#[test]
fn the_divider_publishes_range_value_semantics() {
    let runtime = split(
        0.4.into(),
        SplitOptions::new().min_ratio(0.2).max_ratio(0.8).step(0.05),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let divider = snapshot.find_label(LABEL).expect("the divider label");
    assert_eq!(divider.semantics().role(), Some(Role::Separator));
    assert_eq!(divider.text_value(), Some("40"));
    let range = divider.semantics().value_range().expect("range semantics");
    assert_eq!(
        (range.min(), range.max(), range.step()),
        (Some(20.0), Some(80.0), Some(5.0))
    );
    assert!(divider.semantics().has_action(SnapshotAction::Input));
    assert_eq!(
        divider.semantics().orientation(),
        Some(SnapshotOrientation::Vertical),
        "a horizontal split has a vertical divider"
    );
}

#[test]
fn a_vertical_split_reports_a_horizontal_divider() {
    let runtime = split(
        0.5.into(),
        SplitOptions::new().orientation(SplitOrientation::Vertical),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let divider = snapshot.find_label(LABEL).expect("the divider label");
    assert_eq!(
        divider.semantics().orientation(),
        Some(SnapshotOrientation::Horizontal)
    );
}

#[test]
fn the_start_pane_uses_a_percentage_extent() {
    use zenui_style::cascade::{LengthPercentage, SizeValue};
    let runtime = split(0.25.into(), SplitOptions::new().direction(Direction::Ltr));
    let snapshot = runtime.presentation().expect("snapshot");
    let start = snapshot
        .elements()
        .find(|element| {
            let computed = crate::test_seam::resolve_snapshot_element(element);
            matches!(
                computed.layout.width,
                SizeValue::Length(LengthPercentage::Percent(p)) if (p.to_f32_ratio() - 0.25).abs() < 0.01
            )
        })
        .expect("the start pane width");
    assert!(start.children().next().is_some(), "the pane mounts content");
}

#[test]
fn invalid_options_are_rejected_at_mount() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(move || {
        ResizableSplit::builder()
            .label(LABEL)
            .ratio(SplitRatio::Uncontrolled(0.5))
            .start(text_children("start"))
            .end(text_children("end"))
            .on_change(|_ratio: f32| {})
            .on_change_end(|_ratio: f32| {})
            .options(SplitOptions::new().min_ratio(0.7).max_ratio(0.3))
            .mount()
    });
    assert!(result.is_err());
}

#[test]
fn an_empty_label_is_rejected_at_mount() {
    let mut runtime = Runtime::new();
    let result = runtime.mount(move || {
        ResizableSplit::builder()
            .label("   ")
            .ratio(0.5)
            .start(text_children("start"))
            .end(text_children("end"))
            .on_change(|_ratio: f32| {})
            .on_change_end(|_ratio: f32| {})
            .options(SplitOptions::new())
            .mount()
    });
    assert!(result.is_err());
}

#[test]
fn the_fixed_root_size_is_declared_inline() {
    use zenui_style::cascade::{FixedPx, LengthPercentage, SizeValue};
    let runtime = split(
        0.5.into(),
        SplitOptions::new()
            .width(Length::px(320.0))
            .height(Length::px(200.0)),
    );
    let snapshot = runtime.presentation().expect("snapshot");
    let root = snapshot.roots().first().expect("the split root");
    let SnapshotNode::Element(root) = root else {
        panic!("the split root is an element");
    };
    let computed = crate::test_seam::resolve_snapshot_element(root);
    assert_eq!(
        computed.layout.width,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(320)))
    );
    assert_eq!(
        computed.layout.height,
        SizeValue::Length(LengthPercentage::Px(FixedPx::from_px_i32(200)))
    );
}
