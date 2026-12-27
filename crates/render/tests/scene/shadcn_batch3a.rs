//! Batch 3A（`Checkbox`、`Switch`、`RadioGroup`、`Toggle`、`ToggleGroup`、`Slider`）的
//! 场景几何、百分比响应式布局、LTR/RTL 镜像与状态指示器回归。

use zenui::prelude::*;
use zenui::shadcn::{
    Checkbox, RadioGroup, RadioGroupItem, Slider, Switch, SwitchSize, Toggle, ToggleGroup,
    ToggleGroupItem, ToggleGroupStyle, ToggleSize, ToggleVariant,
};
use zenui::style::Direction;
use zenui::ui::{
    CheckboxValue, RadioGroupContext, SliderOrientation, ToggleGroupContext, ToggleGroupValue,
};
use zenui_render::{InteractionPaths, Scene, SceneEnv, Viewport};

#[test]
fn slider_percentage_layout_adapts_to_container_width_rtl_and_vertical() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-col gap-4 p-4">
                <view class="w-[200px]">
                    <Slider
                        value={50.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        thumb_labels={vec![String::from("Narrow50")]}
                    />
                </view>
                <view class="w-[400px]">
                    <Slider
                        value={50.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        thumb_labels={vec![String::from("Wide50")]}
                    />
                </view>
                <view class="w-[200px]">
                    <Slider
                        value={25.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        thumb_labels={vec![String::from("Ltr25")]}
                    />
                </view>
                <view class="w-[200px]">
                    <Slider
                        value={25.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        direction={Direction::Rtl}
                        thumb_labels={vec![String::from("Rtl25")]}
                    />
                </view>
                <view class="h-[200px] flex flex-row gap-8">
                    <Slider
                        value={25.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        orientation={SliderOrientation::Vertical}
                        thumb_labels={vec![String::from("Vert25")]}
                    />
                    <Slider
                        value={75.0}
                        min={0.0}
                        max={100.0}
                        step={1.0}
                        orientation={SliderOrientation::Vertical}
                        thumb_labels={vec![String::from("Vert75")]}
                    />
                </view>
            </view>
        }
    })
    .expect("mount sliders");

    let snap = app.presentation().expect("snapshot");
    let vp = Viewport::new(600.0, 500.0, 1.0).expect("viewport");
    let scene = Scene::build_with(
        &snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("scene");

    let visual_of = |label: &str| {
        let id = snap.find_label(label).expect(label).id();
        scene.node(id).expect(label).visual_bounds()
    };

    // 1. 百分比响应式 + -translate-x-1/2 居中：容器从 200px 扩到 400px，50% thumb 视觉中心严格翻倍（100px / 200px）。
    let narrow = visual_of("Narrow50");
    let wide = visual_of("Wide50");
    let narrow_cx = narrow.x + narrow.width / 2.0 - 16.0;
    let wide_cx = wide.x + wide.width / 2.0 - 16.0;
    assert!(
        (narrow_cx - 100.0).abs() < 1.0 && (wide_cx - 200.0).abs() < 1.0,
        "percentage thumb visual centers must track container width: narrow={narrow_cx}, wide={wide_cx}"
    );

    // 2. LTR vs RTL：25% 在 LTR 位于左半（50px），在 RTL 位于右半（150px）。
    let ltr25 = visual_of("Ltr25");
    let rtl25 = visual_of("Rtl25");
    let ltr_cx = ltr25.x + ltr25.width / 2.0 - 16.0;
    let rtl_cx = rtl25.x + rtl25.width / 2.0 - 16.0;
    assert!(
        (ltr_cx - 50.0).abs() < 1.0 && (rtl_cx - 150.0).abs() < 1.0,
        "RTL slider must mirror 25% visual center to right half: ltr={ltr_cx}, rtl={rtl_cx}"
    );

    // 3. 垂直轨道自底向上增长：75% 的视觉 y 严格小于 25% 的 y。
    let v25 = visual_of("Vert25");
    let v75 = visual_of("Vert75");
    assert!(
        v75.y + 40.0 < v25.y,
        "vertical slider 75% must sit well above 25%: v75={v75:?}, v25={v25:?}"
    );
}

#[test]
fn switch_sizes_checkbox_states_radio_and_toggle_group_seams_build_clean_scenes() {
    let mut app = Runtime::new();
    app.mount(|| {
        let radio_ctx = RadioGroupContext::new("a");
        let tg_ctx = ToggleGroupContext::new(ToggleGroupValue::single("left"));
        let attached = ToggleGroupStyle::new()
            .variant(ToggleVariant::Outline)
            .size(ToggleSize::Default)
            .spacing(0);
        view! {
            <view class="flex flex-col gap-3 p-4">
                <view class="flex flex-row items-center gap-3">
                    <Checkbox aria:label="CbUnchecked" checked={false} />
                    <Checkbox aria:label="CbChecked" checked={true} />
                    <Checkbox aria:label="CbMixed" checked={CheckboxValue::indeterminate()} />
                </view>
                <view class="flex flex-row items-center gap-3">
                    <Switch aria:label="SwDefault" size={SwitchSize::Default} checked={true} />
                    <Switch aria:label="SwSm" size={SwitchSize::Sm} checked={true} />
                </view>
                <RadioGroup aria:label="Rg" context={radio_ctx}>
                    <RadioGroupItem context={radio_ctx} value="a" aria:label="RadioA" />
                    <RadioGroupItem context={radio_ctx} value="b" aria:label="RadioB" />
                </RadioGroup>
                <Toggle aria:label="SoloToggle" variant={ToggleVariant::Outline} pressed={true}>"Bold"</Toggle>
                <ToggleGroup aria:label="AttachedTg" context={tg_ctx} style_config={attached}>
                    <ToggleGroupItem context={tg_ctx} value="left" style_config={attached} aria:label="TgLeft">"L"</ToggleGroupItem>
                    <ToggleGroupItem context={tg_ctx} value="mid" style_config={attached} aria:label="TgMid">"M"</ToggleGroupItem>
                    <ToggleGroupItem context={tg_ctx} value="right" style_config={attached} aria:label="TgRight">"R"</ToggleGroupItem>
                </ToggleGroup>
            </view>
        }
    })
    .expect("mount controls");

    let snap = app.presentation().expect("snapshot");
    let vp = Viewport::new(480.0, 360.0, 1.0).expect("viewport");

    for dir in [Direction::Ltr, Direction::Rtl] {
        let env = SceneEnv::default().with_direction(dir);
        let scene =
            Scene::build_with(&snap, vp, &env, &InteractionPaths::default()).expect("build scene");

        let sw_def = scene
            .node(snap.find_label("SwDefault").expect("sw def").id())
            .expect("sw def")
            .rect();
        let sw_sm = scene
            .node(snap.find_label("SwSm").expect("sw sm").id())
            .expect("sw sm")
            .rect();
        assert!(
            (sw_def.width - 32.0).abs() < 0.5 && (sw_sm.width - 24.0).abs() < 0.5,
            "Switch Default/Sm widths must match nova spec: def={sw_def:?}, sm={sw_sm:?}"
        );

        let cb_checked = scene
            .node(snap.find_label("CbChecked").expect("cb checked").id())
            .expect("cb checked")
            .rect();
        assert!(
            (cb_checked.width - 16.0).abs() < 0.5 && (cb_checked.height - 16.0).abs() < 0.5,
            "Checkbox must be 16x16: {cb_checked:?}"
        );

        let tg_mid = scene
            .node(snap.find_label("TgMid").expect("tg mid").id())
            .expect("tg mid");
        assert!(
            tg_mid
                .computed_style()
                .paint
                .border_radius
                .top_left
                .resolve_px(0.0)
                .abs()
                < 0.05,
            "attached ToggleGroup middle item must flatten inner corner radius in {dir:?}"
        );
    }
}
