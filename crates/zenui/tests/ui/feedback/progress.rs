//! `Progress` 的夹取、RangeValue、百分比宽度、动态更新与挂载校验。

use zenui::prelude::*;
use zenui::style::cascade::BuiltinAnimationVal;
use zenui::style::token::ColorToken;
use zenui::ui::{Progress, ProgressOptions, ProgressTone, ProgressValue};

use super::support::{
    animation, bg, children, direct_text, element, label_id, resolved, snapshot, width,
};

fn determinate(value: f64, options: ProgressOptions) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Progress label="Upload" value={value} options={options} />
            }
        })
        .expect("mount");
    runtime
}

fn indeterminate(options: ProgressOptions) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Progress
                    label="Upload"
                    value={ProgressValue::indeterminate()}
                    options={options}
                />
            }
        })
        .expect("mount");
    runtime
}

#[test]
fn determinate_progress_clamps_and_publishes_a_read_only_range() {
    for (value, expected) in [(-1.0, "0"), (42.0, "42"), (101.0, "100"), (f64::NAN, "0")] {
        let runtime = determinate(value, ProgressOptions::default());
        let presenting = snapshot(&runtime);
        let progress = element(&presenting, "Upload");
        assert_eq!(progress.tag(), "view");
        assert_eq!(
            progress.semantics().role(),
            Some(Role::ProgressBar),
            "{value} keeps the progressbar role"
        );
        assert_eq!(progress.label(), Some("Upload"));
        assert_eq!(
            progress.attr("value").and_then(|attr| attr.as_text()),
            Some(expected),
            "{value} publishes the clamped value"
        );
        let range = progress
            .semantics()
            .value_range()
            .expect("determinate progress exposes a range");
        assert_eq!(range.min(), Some(0.0));
        assert_eq!(range.max(), Some(100.0));
        assert!(
            progress.semantics().actions().is_empty(),
            "progress never emits or accepts actions"
        );
        let fill = children(progress)[0];
        assert_eq!(
            width(fill),
            Some(Length::percent(
                expected.parse::<f32>().expect("expected percent")
            )),
            "{value} fills the clamped fraction"
        );
        assert_eq!(
            animation(fill),
            BuiltinAnimationVal::None,
            "determinate fills do not pulse"
        );
    }
}

#[test]
fn max_scales_the_fill_and_the_optional_value_text() {
    let runtime = determinate(50.0, ProgressOptions::default().max(200.0).show_value(true));
    let presenting = snapshot(&runtime);
    let progress = element(&presenting, "Upload");
    assert_eq!(
        progress.attr("value").and_then(|attr| attr.as_text()),
        Some("50")
    );
    let range = progress.semantics().value_range().expect("range");
    assert_eq!(range.max(), Some(200.0));
    let fill = children(progress)[0];
    assert_eq!(width(fill), Some(Length::percent(25.0)));
    let value_text = presenting
        .elements()
        .find(|element| direct_text(element).as_deref() == Some("25%"))
        .expect("the visible text is the percentage of the maximum");
    assert_eq!(
        resolved(value_text).text.text_align,
        zenui::style::cascade::TextAlignVal::End,
        "value text aligns to the inline end"
    );
}

/// 在组件内部持有 signal，并用两个按钮在 turn 内推进它。
#[component]
fn LiveProgress() -> MountResult<MountPlan> {
    let value = signal(25.0_f64);
    view! {
        <view>
            <Progress
                label="Upload"
                value={value}
                options={ProgressOptions::default().show_value(true)}
            />
            <button aria:label="bump" on:click={move || value.set(75.0)}>"b"</button>
            <button aria:label="nan" on:click={move || value.set(f64::NAN)}>"n"</button>
        </view>
    }
}

#[test]
fn a_reactive_value_updates_the_committed_range_and_fill() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <LiveProgress /> }).expect("mount");
    let presenting = snapshot(&runtime);
    assert_eq!(
        element(&presenting, "Upload")
            .attr("value")
            .and_then(|attr| attr.as_text()),
        Some("25")
    );

    runtime
        .click_node(label_id(&runtime, "bump"))
        .expect("bump");
    let presenting = snapshot(&runtime);
    let progress = element(&presenting, "Upload");
    assert_eq!(
        progress.attr("value").and_then(|attr| attr.as_text()),
        Some("75")
    );
    let fill = children(progress)[0];
    assert_eq!(width(fill), Some(Length::percent(75.0)));
    assert!(
        presenting
            .elements()
            .any(|element| direct_text(element).as_deref() == Some("75%")),
        "the visible percentage follows the reactive value"
    );

    runtime.click_node(label_id(&runtime, "nan")).expect("nan");
    let presenting = snapshot(&runtime);
    let progress = element(&presenting, "Upload");
    assert_eq!(
        progress.attr("value").and_then(|attr| attr.as_text()),
        Some("0"),
        "a NaN write falls back to zero instead of poisoning the range"
    );
}

#[test]
fn indeterminate_progress_has_no_range_value_and_pulses_a_partial_bar() {
    let runtime = indeterminate(ProgressOptions::default().show_value(true));
    let presenting = snapshot(&runtime);
    let progress = element(&presenting, "Upload");
    assert_eq!(progress.semantics().role(), Some(Role::ProgressBar));
    assert_eq!(
        progress.semantics().state(SnapshotState::Indeterminate),
        Some(true)
    );
    assert_eq!(
        progress.semantics().value_range(),
        None,
        "an indeterminate bar publishes no writable range"
    );
    assert_eq!(progress.attr("value").and_then(|attr| attr.as_text()), None);
    let fill = children(progress)[0];
    assert_eq!(width(fill), Some(Length::percent(35.0)));
    assert_eq!(
        animation(fill),
        BuiltinAnimationVal::Pulse,
        "the partial bar breathes"
    );
    assert_eq!(
        children(progress).len(),
        1,
        "there is no meaningful numeric text to show"
    );
}

#[test]
fn tones_select_theme_backgrounds() {
    let runtime = determinate(30.0, ProgressOptions::default().tone(ProgressTone::Danger));
    let presenting = snapshot(&runtime);
    let progress = element(&presenting, "Upload");
    let fill = children(progress)[0];
    assert_eq!(
        bg(fill),
        crate::cascade_probe::token_rgba(ColorToken::Destructive)
    );
}

#[test]
fn invalid_max_and_empty_labels_are_rejected_at_mount() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Progress
                    label="Upload"
                    value={10.0}
                    options={ProgressOptions::default().max(0.0)}
                />
            }
        })
        .expect_err("a zero maximum is not a range");
    assert!(
        matches!(error, MountError::Component("Progress")),
        "{error:?}"
    );

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Progress label="  " value={10.0} options={ProgressOptions::default()} />
            }
        })
        .expect_err("whitespace is not a name");
    assert!(
        matches!(error, MountError::Component("Progress")),
        "{error:?}"
    );
}
