//! `Progress` 的无样式部件原语（`zenui::ui`）与 nova 5 部件皮肤家族（`zenui::shadcn`）。

use zenui::prelude::*;
use zenui::shadcn::{
    Progress as ShadcnProgress, ProgressIndicator as ShadcnProgressIndicator,
    ProgressLabel as ShadcnProgressLabel, ProgressTrack as ShadcnProgressTrack,
    ProgressValue as ShadcnProgressValue,
};
use zenui::style::cascade::BuiltinAnimationVal;
use zenui::ui::{
    Progress as UiProgress, ProgressContext, ProgressIndicator as UiProgressIndicator,
    ProgressLabel as UiProgressLabel, ProgressReading, ProgressTrack as UiProgressTrack,
    ProgressValue as UiProgressValue,
};

use super::support::{
    animation, children, direct_text, element, height, label_id, snapshot, width,
};

fn attr_text<'a>(el: &'a SnapshotElement, name: &str) -> Option<&'a str> {
    el.attr(name).and_then(SnapshotAttr::as_text)
}

#[test]
fn unstyled_progress_clamps_ranges_scales_min_max_and_publishes_status_attrs() {
    for (value, expected, expected_complete) in [
        (-5.0, "0", false),
        (42.0, "42", false),
        (100.0, "100", true),
        (150.0, "100", true),
        (f64::NAN, "0", false),
    ] {
        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(move || {
                view! {
                    <UiProgress aria:label="Upload" value={value}>
                        <UiProgressLabel aria:label="Lbl" value={value}>"Upload"</UiProgressLabel>
                        <UiProgressTrack value={value}>
                            <UiProgressIndicator aria:label="Fill" value={value} />
                        </UiProgressTrack>
                        <UiProgressValue aria:label="Val" value={value} />
                    </UiProgress>
                }
            })
            .expect("mount unstyled progress");
        let snap = snapshot(&runtime);
        let root = element(&snap, "Upload");
        assert_eq!(root.semantics().role(), Some(Role::ProgressBar));
        assert_eq!(attr_text(root, "value"), Some(expected));
        assert_eq!(
            root.attr("data-complete").and_then(SnapshotAttr::as_bool),
            Some(expected_complete)
        );
        assert_eq!(
            root.attr("data-progressing")
                .and_then(SnapshotAttr::as_bool),
            Some(!expected_complete)
        );
        let range = root.semantics().value_range().expect("determinate range");
        assert_eq!(range.min(), Some(0.0));
        assert_eq!(range.max(), Some(100.0));
        assert!(root.semantics().actions().is_empty());

        let fill = element(&snap, "Fill");
        assert_eq!(
            width(fill),
            Some(Length::percent(expected.parse::<f32>().unwrap()))
        );
        let val = element(&snap, "Val");
        assert_eq!(val.semantics().state(SnapshotState::AriaHidden), Some(true));
        assert_eq!(
            direct_text(val).as_deref(),
            Some(format!("{expected}%").as_str())
        );
    }

    // 自定义 [min, max] 区间缩放填充百分比。
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            let ctx = ProgressContext::new(60.0).min(10.0).max(210.0);
            let ctx_ind = ctx.clone();
            let ctx_val = ctx.clone();
            view! {
                <UiProgress aria:label="Scaled" value={ctx}>
                    <UiProgressIndicator aria:label="ScaledFill" value={ctx_ind} />
                    <UiProgressValue aria:label="ScaledVal" value={ctx_val} />
                </UiProgress>
            }
        })
        .expect("mount custom min/max");
    let snap = snapshot(&runtime);
    let root = element(&snap, "Scaled");
    let range = root.semantics().value_range().expect("range");
    assert_eq!(range.min(), Some(10.0));
    assert_eq!(range.max(), Some(210.0));
    assert_eq!(
        width(element(&snap, "ScaledFill")),
        Some(Length::percent(25.0))
    );
    assert_eq!(
        direct_text(element(&snap, "ScaledVal")).as_deref(),
        Some("25%")
    );
}

#[test]
fn reactive_progress_transitions_cleanly_between_determinate_complete_and_indeterminate() {
    #[component]
    fn LiveProgress() -> MountResult<MountPlan> {
        let reading: Signal<Option<f64>> = signal(Some(25.0));
        let label_ref = element_ref();
        view! {
            <view>
                <ShadcnProgress aria:label="Upload" labelled-by={label_ref} value={reading}>
                    <ShadcnProgressLabel ref={label_ref} value={reading}>"Uploading"</ShadcnProgressLabel>
                    <ShadcnProgressValue aria:label="Pct" value={reading} />
                </ShadcnProgress>
                <button aria:label="to-100" on:click={move || reading.set(Some(100.0))}>"100"</button>
                <button aria:label="to-indet" on:click={move || reading.set(None)}>"indet"</button>
                <button aria:label="to-75" on:click={move || reading.set(Some(75.0))}>"75"</button>
                <button aria:label="to-nan" on:click={move || reading.set(Some(f64::NAN))}>"nan"</button>
            </view>
        }
    }

    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime.mount(|| view! { <LiveProgress /> }).expect("mount");

    let snap = snapshot(&runtime);
    let root = element(&snap, "Upload");
    assert_eq!(attr_text(root, "data-slot"), Some("progress"));
    assert_eq!(attr_text(root, "value"), Some("25"));
    assert_eq!(direct_text(element(&snap, "Pct")).as_deref(), Some("25%"));

    // 默认自动追加的 ProgressTrack -> ProgressIndicator 结构验证。
    let track = children(root)
        .into_iter()
        .find(|el| attr_text(el, "data-slot") == Some("progress-track"))
        .expect("auto-appended ProgressTrack");
    let ind = children(track)
        .into_iter()
        .find(|el| attr_text(el, "data-slot") == Some("progress-indicator"))
        .expect("auto-appended ProgressIndicator");
    assert_eq!(width(ind), Some(Length::percent(25.0)));
    assert_eq!(animation(ind), BuiltinAnimationVal::None);

    // 推进到 100% -> complete。
    runtime
        .click_node(label_id(&runtime, "to-100"))
        .expect("100");
    let snap = snapshot(&runtime);
    let root = element(&snap, "Upload");
    assert_eq!(attr_text(root, "value"), Some("100"));
    assert_eq!(
        root.attr("data-complete").and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    assert_eq!(direct_text(element(&snap, "Pct")).as_deref(), Some("100%"));

    // 切到不确定态 -> 清除 RangeValue 与 value，启用 pulse 35% 占位条。
    runtime
        .click_node(label_id(&runtime, "to-indet"))
        .expect("indet");
    let snap = snapshot(&runtime);
    let root = element(&snap, "Upload");
    assert_eq!(
        root.semantics().state(SnapshotState::Indeterminate),
        Some(true)
    );
    assert_eq!(root.semantics().value_range(), None);
    assert_eq!(attr_text(root, "value"), None);
    assert_eq!(
        root.attr("data-indeterminate")
            .and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let track = children(root)
        .into_iter()
        .find(|el| attr_text(el, "data-slot") == Some("progress-track"))
        .expect("track");
    let ind = children(track)[0];
    assert_eq!(width(ind), Some(Length::percent(35.0)));
    assert_eq!(animation(ind), BuiltinAnimationVal::Pulse);
    assert_eq!(direct_text(element(&snap, "Pct")).as_deref(), Some(""));

    // 切回确定态 75%。
    runtime.click_node(label_id(&runtime, "to-75")).expect("75");
    let snap = snapshot(&runtime);
    let root = element(&snap, "Upload");
    assert_eq!(attr_text(root, "value"), Some("75"));
    assert!(root.semantics().value_range().is_some());
    assert_eq!(direct_text(element(&snap, "Pct")).as_deref(), Some("75%"));

    // 写入 NaN 回落到 min (0)。
    runtime
        .click_node(label_id(&runtime, "to-nan"))
        .expect("nan");
    let snap = snapshot(&runtime);
    assert_eq!(attr_text(element(&snap, "Upload"), "value"), Some("0"));
}

#[test]
fn shadcn_progress_custom_track_and_invalid_bounds_rejection() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    runtime
        .mount(|| {
            view! {
                <ShadcnProgress aria:label="Custom" value={ProgressReading::indeterminate()} custom_track={true}>
                    <ShadcnProgressTrack aria:label="CustomTrack" value={ProgressReading::indeterminate()} class="h-3">
                        <ShadcnProgressIndicator aria:label="CustomInd" value={ProgressReading::indeterminate()} />
                    </ShadcnProgressTrack>
                </ShadcnProgress>
            }
        })
        .expect("mount custom track");
    let snap = snapshot(&runtime);
    let root = element(&snap, "Custom");
    assert_eq!(
        children(root).len(),
        1,
        "custom_track=true must not append a duplicate track"
    );
    assert_eq!(height(element(&snap, "CustomTrack")), Some(px(12.0)));
    assert_eq!(
        animation(element(&snap, "CustomInd")),
        BuiltinAnimationVal::Pulse
    );

    // min >= max 或非有限边界必须在挂载期拒绝。
    for (min, max) in [
        (0.0, 0.0),
        (10.0, 5.0),
        (f64::NAN, 100.0),
        (0.0, f64::INFINITY),
    ] {
        let mut rt = Runtime::with_clock(FakeClock::new());
        let err = rt
            .mount(move || view! { <UiProgress value={10.0} min={min} max={max} /> })
            .expect_err("invalid range bounds must fail at mount");
        assert!(matches!(err, MountError::Component("Progress")), "{err:?}");
    }
}
