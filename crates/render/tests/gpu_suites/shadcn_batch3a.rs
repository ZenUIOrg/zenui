//! Batch 3A（`Checkbox`、`Switch`、`RadioGroup`、`Toggle`、`ToggleGroup`、`Slider`）
//! 离屏 DX12 GPU 像素回读与 Zero-Vello 验收（Light / Dark / High Contrast）。

use super::*;
use zenui::shadcn::{
    Checkbox, RadioGroup, RadioGroupItem, Slider, Switch, SwitchSize, Toggle, ToggleGroup,
    ToggleGroupItem, ToggleGroupStyle, ToggleSize, ToggleVariant,
};
use zenui::ui::{
    CheckboxValue, RadioGroupContext, SliderOrientation, ToggleGroupContext, ToggleGroupValue,
};

#[test]
fn shadcn_batch3a_selection_toggle_slider_gpu_pixels_across_light_dark_and_high_contrast() {
    let Some(context) = context() else { return };

    let mut app = Runtime::new();
    app.mount(|| {
        let radio_ctx = RadioGroupContext::new("pro");
        let tg_ctx = ToggleGroupContext::new(ToggleGroupValue::single("center"));
        let attached = ToggleGroupStyle::new()
            .variant(ToggleVariant::Outline)
            .size(ToggleSize::Default)
            .spacing(0);
        view! {
            <view class="w-[560px] h-[360px] flex flex-col gap-4 p-5 bg-background text-foreground">
                <view class="flex flex-row items-center gap-4 bg-transparent">
                    <Checkbox aria:label="GpuCbChecked" checked={true} />
                    <Checkbox aria:label="GpuCbMixed" checked={CheckboxValue::indeterminate()} />
                    <Checkbox aria:label="GpuCbInvalid" checked={false} aria:invalid={true} />
                    <Switch aria:label="GpuSwDefaultOn" size={SwitchSize::Default} checked={true} />
                    <Switch aria:label="GpuSwDefaultOff" size={SwitchSize::Default} checked={false} />
                    <Switch aria:label="GpuSwSmOn" size={SwitchSize::Sm} checked={true} />
                </view>

                <RadioGroup aria:label="GpuRadioGroup" context={radio_ctx} class="flex flex-row gap-4">
                    <RadioGroupItem context={radio_ctx} value="free" aria:label="GpuRadioOff" />
                    <RadioGroupItem context={radio_ctx} value="pro" aria:label="GpuRadioOn" />
                </RadioGroup>

                <view class="flex flex-row items-center gap-4 bg-transparent">
                    <Toggle aria:label="GpuToggleOn" variant={ToggleVariant::Outline} pressed={true}>
                        <icon glyph={zenui_icons_lucide::BOLD} />
                        "Bold"
                    </Toggle>
                    <ToggleGroup aria:label="GpuToggleGroup" context={tg_ctx} style_config={attached}>
                        <ToggleGroupItem context={tg_ctx} value="left" style_config={attached} aria:label="GpuTgLeft">"Left"</ToggleGroupItem>
                        <ToggleGroupItem context={tg_ctx} value="center" style_config={attached} aria:label="GpuTgCenter">"Center"</ToggleGroupItem>
                        <ToggleGroupItem context={tg_ctx} value="right" style_config={attached} aria:label="GpuTgRight">"Right"</ToggleGroupItem>
                    </ToggleGroup>
                </view>

                <view class="flex flex-row items-center gap-6 bg-transparent">
                    <view class="flex-1 flex flex-col gap-5 bg-transparent">
                        <Slider
                            value={60.0}
                            min={0.0}
                            max={100.0}
                            step={1.0}
                            thumb_labels={vec![String::from("GpuSliderSingle")]}
                        />
                        <Slider
                            value={(25.0, 75.0)}
                            min={0.0}
                            max={100.0}
                            step={5.0}
                            thumb_labels={vec![
                                String::from("GpuSliderLo"),
                                String::from("GpuSliderHi"),
                            ]}
                        />
                    </view>
                    <view class="h-32 bg-transparent">
                        <Slider
                            value={50.0}
                            min={0.0}
                            max={100.0}
                            step={5.0}
                            orientation={SliderOrientation::Vertical}
                            thumb_labels={vec![String::from("GpuSliderVert")]}
                        />
                    </view>
                </view>
            </view>
        }
    })
    .expect("mount batch3a GPU fixture");

    let snap = app.presentation().expect("snapshot");
    let targets = [
        "GpuCbChecked",
        "GpuCbMixed",
        "GpuCbInvalid",
        "GpuSwDefaultOn",
        "GpuSwDefaultOff",
        "GpuSwSmOn",
        "GpuRadioOff",
        "GpuRadioOn",
        "GpuToggleOn",
        "GpuToggleGroup",
        "GpuSliderSingle",
        "GpuSliderLo",
        "GpuSliderHi",
        "GpuSliderVert",
    ];
    let viewport = Viewport::new(560.0, 360.0, 1.0).expect("viewport");
    let light_env = SceneEnv::default().with_theme(Theme::light());
    let dark_env = SceneEnv::default().with_theme(Theme::dark());
    let hc_env = SceneEnv::default()
        .with_theme(Theme::light())
        .with_high_contrast(true)
        .with_forced_colors(true);

    let mut light_bg = None;
    let mut dark_bg = None;

    for (name, env) in [
        ("light", &light_env),
        ("dark", &dark_env),
        ("high_contrast", &hc_env),
    ] {
        let sc = Scene::build_with(&snap, viewport, env, &InteractionPaths::default())
            .expect("build batch3a scene");
        let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 560, 360);
        let bg_pixel = px.at(2, 2);
        if name == "light" {
            light_bg = Some(bg_pixel);
        } else if name == "dark" {
            dark_bg = Some(bg_pixel);
        }

        for label in targets {
            let id = snap.find_label(label).expect(label).id();
            let rect = sc.node(id).expect(label).rect();
            assert!(
                rect.width >= 10.0 && rect.height >= 10.0,
                "{name}/{label} must have visible layout rect: {rect:?}"
            );
            let x0 = rect.x.max(0.0) as u32;
            let y0 = rect.y.max(0.0) as u32;
            let x1 = rect.right().min(560.0) as u32;
            let y1 = rect.bottom().min(360.0) as u32;
            let mut non_bg = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if px.at(x, y) != bg_pixel {
                        non_bg += 1;
                    }
                }
            }
            assert!(
                non_bg > 10,
                "{name}/{label} must paint visible pixels (got {non_bg} non-bg pixels in {rect:?})"
            );
        }
    }

    assert_ne!(
        light_bg, dark_bg,
        "Light and Dark themes must paint distinct backgrounds"
    );
}
