//! `Meter` 的区间、阈值颜色、数值文本与动态更新。

use zenui::prelude::*;
use zenui::style::token::ColorToken;
use zenui::style::{Color, Property, StyleValue};
use zenui::ui::{Meter, MeterOptions, ProgressSize};

use super::support::{children, direct_text, element, label_id, snapshot, style, width};

fn meter(value: f64, options: MeterOptions) -> Runtime {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(move || {
            view! {
                <Meter label="Storage" value={value} options={options} />
            }
        })
        .expect("mount");
    runtime
}

fn background(element: &zenui::presentation::SnapshotElement) -> StyleValue {
    element
        .styles()
        .iter()
        .rev()
        .find(|declaration| {
            declaration.property() == Property::Background
                && declaration.condition() == Condition::Base
        })
        .map(|declaration| declaration.value())
        .expect("a base background")
}

fn token(value: ColorToken) -> StyleValue {
    StyleValue::Color(Color::Token(value))
}

#[test]
fn a_meter_publishes_a_clamped_read_only_range_and_a_fill_fraction() {
    for (value, expected) in [(-10.0, "0"), (42.0, "42"), (120.0, "100"), (f64::NAN, "0")] {
        let runtime = meter(value, MeterOptions::default());
        let presenting = snapshot(&runtime);
        let meter = element(&presenting, "Storage");
        assert_eq!(meter.semantics().role(), Some(Role::Meter));
        assert_eq!(
            meter.attr("value").and_then(|attr| attr.as_text()),
            Some(expected),
            "{value} publishes the clamped reading"
        );
        let range = meter
            .semantics()
            .value_range()
            .expect("a meter exposes a range");
        assert_eq!(range.min(), Some(0.0));
        assert_eq!(range.max(), Some(100.0));
        assert!(
            meter.semantics().actions().is_empty(),
            "a meter has no writable value path"
        );
        assert_eq!(
            width(children(meter)[0]),
            Some(Length::percent(expected.parse::<f32>().unwrap())),
            "{value} fills the clamped fraction"
        );
    }
}

#[test]
fn a_non_zero_minimum_scales_the_fill_and_publishes_its_bounds() {
    let runtime = meter(
        15.0,
        MeterOptions::new().min(10.0).max(20.0).show_value(true),
    );
    let presenting = snapshot(&runtime);
    let meter = element(&presenting, "Storage");
    let range = meter.semantics().value_range().expect("range");
    assert_eq!(range.min(), Some(10.0));
    assert_eq!(range.max(), Some(20.0));
    assert_eq!(
        meter.attr("value").and_then(|attr| attr.as_text()),
        Some("15")
    );
    assert_eq!(width(children(meter)[0]), Some(Length::percent(50.0)));
    assert!(
        presenting
            .elements()
            .any(|element| direct_text(element).as_deref() == Some("15")),
        "show_value renders the reading itself"
    );
}

#[test]
fn thresholds_color_the_fill_with_semantic_tokens() {
    let thresholds = MeterOptions::new().thresholds(30.0, 70.0, 50.0);
    let cases = [
        (20.0, ColorToken::Warning),
        (50.0, ColorToken::Success),
        (90.0, ColorToken::Warning),
        (70.0, ColorToken::Warning),
    ];
    for (value, expected) in cases {
        let runtime = meter(value, thresholds.clone());
        let presenting = snapshot(&runtime);
        let fill = children(element(&presenting, "Storage"))[0];
        assert_eq!(background(fill), token(expected), "value {value}");
    }

    // 最优值落在低段时，高段是离最优最远的一段。
    let low_optimum = MeterOptions::new().thresholds(30.0, 70.0, 10.0);
    let runtime = meter(90.0, low_optimum);
    let presenting = snapshot(&runtime);
    let fill = children(element(&presenting, "Storage"))[0];
    assert_eq!(background(fill), token(ColorToken::Destructive));

    let runtime = meter(10.0, MeterOptions::default());
    let presenting = snapshot(&runtime);
    let fill = children(element(&presenting, "Storage"))[0];
    assert_eq!(
        background(fill),
        token(ColorToken::Primary),
        "without thresholds the fill stays neutral"
    );
}

#[test]
fn sizes_change_only_the_track_height() {
    let runtime = meter(40.0, MeterOptions::default().size(ProgressSize::Small));
    let presenting = snapshot(&runtime);
    let meter = element(&presenting, "Storage");
    assert_eq!(
        style(meter, Property::Height),
        Some(StyleValue::Token(zenui::style::token::TokenId::Spacing(
            zenui::style::token::SpacingToken::Step1
        )))
    );
}

/// 组件内部持有读数，用两个按钮在 turn 内推进它。
#[component]
fn LiveMeter() -> MountResult<MountPlan> {
    let value = signal(20.0_f64);
    let thresholds = MeterOptions::new()
        .thresholds(30.0, 70.0, 10.0)
        .show_value(true);
    view! {
        <view>
            <Meter label="Storage" value={value} options={thresholds} />
            <button aria:label="middle" on:click={move || value.set(50.0)}>"m"</button>
            <button aria:label="poor" on:click={move || value.set(90.0)}>"p"</button>
        </view>
    }
}

#[test]
fn a_reactive_reading_updates_the_range_fraction_color_and_text() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <LiveMeter /> }).expect("mount");
    let presenting = snapshot(&runtime);
    let meter = element(&presenting, "Storage");
    assert_eq!(width(children(meter)[0]), Some(Length::percent(20.0)));
    assert_eq!(
        background(children(meter)[0]),
        token(ColorToken::Success),
        "the reading starts in the optimum low band"
    );

    runtime
        .click_node(label_id(&runtime, "middle"))
        .expect("middle");
    let presenting = snapshot(&runtime);
    let meter = element(&presenting, "Storage");
    assert_eq!(
        meter.attr("value").and_then(|attr| attr.as_text()),
        Some("50")
    );
    assert_eq!(width(children(meter)[0]), Some(Length::percent(50.0)));
    assert_eq!(background(children(meter)[0]), token(ColorToken::Warning));
    assert!(
        presenting
            .elements()
            .any(|element| direct_text(element).as_deref() == Some("50"))
    );

    runtime
        .click_node(label_id(&runtime, "poor"))
        .expect("poor");
    let presenting = snapshot(&runtime);
    let fill = children(element(&presenting, "Storage"))[0];
    assert_eq!(background(fill), token(ColorToken::Destructive));
}

#[test]
fn invalid_ranges_and_thresholds_are_rejected_at_mount() {
    for options in [
        MeterOptions::default().min(10.0).max(10.0),
        MeterOptions::default().max(f64::INFINITY),
        MeterOptions::default().thresholds(80.0, 70.0, 50.0),
        MeterOptions::default().thresholds(30.0, 120.0, 50.0),
        MeterOptions::default().thresholds(30.0, 70.0, 120.0),
        MeterOptions::default().thresholds(f64::NAN, 70.0, 50.0),
    ] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        let error = runtime
            .mount(move || {
                view! {
                    <Meter label="Storage" value={10.0} options={options} />
                }
            })
            .expect_err("invalid meter options");
        assert!(matches!(error, MountError::Component("Meter")), "{error:?}");
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Meter label="  " value={10.0} options={MeterOptions::default()} />
            }
        })
        .expect_err("a blank label is not a name");
    assert!(matches!(error, MountError::Component("Meter")), "{error:?}");
}
