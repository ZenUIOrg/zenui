//! 组件挂载与语义投影的单元测试。

use zenui_runtime::Runtime;

use super::*;

fn mount_single(
    value: f64,
    options: SliderOptions,
) -> zenui_runtime::MountResult<zenui_runtime::MountPlan> {
    Slider::builder()
        .label("Volume")
        .value(value)
        .min(0.0)
        .max(100.0)
        .step(1.0)
        .on_change(|_value: f64, _| {})
        .on_change_end(|_value: f64, _| {})
        .options(options)
        .mount()
}

#[test]
fn the_single_slider_mounts_and_publishes_range_semantics() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| mount_single(30.0, SliderOptions::default()))
        .expect("mount slider");

    let snapshot = runtime.presentation().expect("snapshot");
    let slider = snapshot.find_label("Volume").expect("slider");
    assert_eq!(slider.tag(), "view");
    assert_eq!(
        slider.semantics().role(),
        Some(zenui_style::vocabulary::Role::Slider)
    );
    assert_eq!(slider.text_value(), Some("30"));
    let range = slider.semantics().value_range().expect("range semantics");
    assert_eq!(
        (range.min(), range.max(), range.step()),
        (Some(0.0), Some(100.0), Some(1.0))
    );
    assert_eq!(
        slider.semantics().orientation(),
        Some(zenui_presentation::SnapshotOrientation::Horizontal)
    );
    assert!(
        slider
            .semantics()
            .has_action(zenui_presentation::SnapshotAction::Input)
    );
    assert_eq!(runtime.texts(), vec!["30"]);
}

#[test]
fn the_range_slider_mounts_two_named_thumbs() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            RangeSlider::builder()
                .label("Price")
                .value((20.0, 80.0))
                .min(0.0)
                .max(100.0)
                .step(5.0)
                .on_change(|_lower: f64, _upper: f64, _| {})
                .on_change_end(|_lower: f64, _upper: f64, _| {})
                .options(SliderOptions::default())
                .mount()
        })
        .expect("mount range slider");

    let snapshot = runtime.presentation().expect("snapshot");
    let group = snapshot.find_label("Price").expect("group");
    assert_eq!(
        group.semantics().role(),
        Some(zenui_style::vocabulary::Role::Group)
    );
    let lower = snapshot.find_label("Price minimum").expect("lower thumb");
    let upper = snapshot.find_label("Price maximum").expect("upper thumb");
    assert_eq!(lower.text_value(), Some("20"));
    assert_eq!(upper.text_value(), Some("80"));
    assert_eq!(
        lower.semantics().role(),
        Some(zenui_style::vocabulary::Role::Slider)
    );
}

#[test]
fn invalid_props_are_rejected_at_mount() {
    let mut runtime = Runtime::new();
    assert!(
        runtime
            .mount(|| {
                Slider::builder()
                    .label("   ")
                    .value(0.0)
                    .min(0.0)
                    .max(1.0)
                    .step(1.0)
                    .on_change(|_value: f64, _| {})
                    .on_change_end(|_value: f64, _| {})
                    .options(SliderOptions::default())
                    .mount()
            })
            .is_err()
    );

    let mut runtime = Runtime::new();
    assert!(
        runtime
            .mount(|| {
                Slider::builder()
                    .label("Volume")
                    .value(0.0)
                    .min(2.0)
                    .max(1.0)
                    .step(1.0)
                    .on_change(|_value: f64, _| {})
                    .on_change_end(|_value: f64, _| {})
                    .options(SliderOptions::default())
                    .mount()
            })
            .is_err()
    );

    let mut runtime = Runtime::new();
    assert!(
        runtime
            .mount(|| {
                Slider::builder()
                    .label("Volume")
                    .value(0.0)
                    .min(0.0)
                    .max(1.0)
                    .step(1.0)
                    .on_change(|_value: f64, _| {})
                    .on_change_end(|_value: f64, _| {})
                    .options(SliderOptions::default().track_length(0.0))
                    .mount()
            })
            .is_err()
    );

    let mut runtime = Runtime::new();
    assert!(
        runtime
            .mount(|| {
                RangeSlider::builder()
                    .label("Price")
                    .value((0.0, 1.0))
                    .min(0.0)
                    .max(1.0)
                    .step(1.0)
                    .on_change(|_lower: f64, _upper: f64, _| {})
                    .on_change_end(|_lower: f64, _upper: f64, _| {})
                    .options(SliderOptions::default().thumb_labels("", "upper"))
                    .mount()
            })
            .is_err()
    );
}

#[test]
fn ticks_are_rendered_as_decorative_marks() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| mount_single(0.0, SliderOptions::default().ticks(5)))
        .expect("mount slider with ticks");

    let snapshot = runtime.presentation().expect("snapshot");
    // 五个刻度、一个刻度条、外层、轨道、填充、thumb 与值文本。
    assert!(
        snapshot.elements().count() >= 10,
        "ticks are mounted as decorative views"
    );
    assert_eq!(
        snapshot
            .elements()
            .filter(
                |element| element.semantics().role() == Some(zenui_style::vocabulary::Role::Spacer)
            )
            .count(),
        10,
        "outer, tick strip, five marks, fill, visual thumb and rail are spacers"
    );
}
