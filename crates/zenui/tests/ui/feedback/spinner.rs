//! `Spinner` 的名称/装饰矩阵、尺寸、色调与旋转声明。

use zenui::prelude::*;
use zenui::style::LoopAnimation;
use zenui::style::token::{ColorToken, SpacingToken, TokenId};
use zenui::ui::{Spinner, SpinnerOptions, SpinnerSize, SpinnerTone};

use super::support::{animation, element, snapshot, style};

#[test]
fn a_labelled_spinner_is_a_named_progressbar_icon() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Spinner label="Loading" options={SpinnerOptions::default()} />
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let spinner = element(&presenting, "Loading");
    assert_eq!(spinner.tag(), "icon");
    assert_eq!(spinner.semantics().role(), Some(Role::ProgressBar));
    assert_eq!(spinner.label(), Some("Loading"));
    assert_eq!(
        spinner.attr("name").and_then(|attr| attr.as_text()),
        Some("loader")
    );
    assert_eq!(
        animation(spinner),
        Some(LoopAnimation::Spin),
        "the loader glyph spins"
    );
    assert_eq!(
        spinner.semantics().value_range(),
        None,
        "a spinner has no determinate range"
    );
    assert!(spinner.semantics().actions().is_empty());
}

#[test]
fn a_decorative_spinner_has_no_name_or_role() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <Spinner label="" options={SpinnerOptions::default().decorative()} />
            }
        })
        .expect("decorative spinners do not need a name");
    let presenting = snapshot(&runtime);
    let spinners = presenting
        .elements()
        .filter(|element| element.tag() == "icon")
        .collect::<Vec<_>>();
    assert_eq!(spinners.len(), 1);
    assert_eq!(spinners[0].semantics().role(), None);
    assert_eq!(spinners[0].label(), None);
    assert_eq!(animation(spinners[0]), Some(LoopAnimation::Spin));
}

#[test]
fn sizes_and_tones_map_to_theme_tokens() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <view>
                    <Spinner
                        label="Small"
                        options={SpinnerOptions::default()
                            .size(SpinnerSize::Small)
                            .tone(SpinnerTone::Muted)}
                    />
                    <Spinner
                        label="Large"
                        options={SpinnerOptions::default()
                            .size(SpinnerSize::Large)
                            .tone(SpinnerTone::Inverse)}
                    />
                </view>
            }
        })
        .expect("mount");
    let presenting = snapshot(&runtime);
    let small = element(&presenting, "Small");
    assert_eq!(
        style(small, Property::Width),
        Some(StyleValue::Token(TokenId::Spacing(SpacingToken::Step4)))
    );
    assert_eq!(
        style(small, Property::TextColor),
        Some(StyleValue::Token(TokenId::Color(
            ColorToken::MutedForeground
        )))
    );
    let large = element(&presenting, "Large");
    assert_eq!(
        style(large, Property::Width),
        Some(StyleValue::Token(TokenId::Spacing(SpacingToken::Step8)))
    );
    assert_eq!(
        style(large, Property::TextColor),
        Some(StyleValue::Token(TokenId::Color(
            ColorToken::PrimaryForeground
        )))
    );
}

#[test]
fn a_non_decorative_spinner_requires_a_name() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    let error = runtime
        .mount(|| {
            view! {
                <Spinner label="   " options={SpinnerOptions::default()} />
            }
        })
        .expect_err("an unnamed progressbar is a mount error");
    assert!(
        matches!(error, MountError::Component("Spinner")),
        "{error:?}"
    );
}
