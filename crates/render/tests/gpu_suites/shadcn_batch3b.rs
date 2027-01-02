//! Batch 3B（`Input`、`Textarea`、`InputGroup`、`Field`、`NativeSelect`）
//! 离屏 DX12 GPU 像素回读与 Pure Tier-0 SDF Zero-Vello 验收（Light / Dark / High Contrast）。

use super::*;
use zenui::shadcn::{
    Field, FieldDescription, FieldError, FieldGroup, FieldLabel, FieldSeparator, Input, InputGroup,
    InputGroupAddon, InputGroupAddonAlign, InputGroupButton, InputGroupButtonSize, InputGroupInput,
    InputGroupText, NativeSelect, NativeSelectOption, NativeSelectSize, Textarea,
};
use zenui::ui::NativeSelectContext;

#[test]
fn shadcn_batch3b_form_inputs_field_and_native_select_gpu_pixels_light_dark_and_hc() {
    let Some(context) = context() else { return };

    let mut app = Runtime::new();
    app.mount(|| {
        let sel_ctx = NativeSelectContext::builder("active")
            .aria_label("GpuNativeSelect")
            .build();
        let sel_sm_ctx = NativeSelectContext::builder("pro")
            .aria_label("GpuNativeSelectSm")
            .build();
        view! {
            <view class="w-[600px] h-[440px] flex flex-col gap-4 p-5 bg-background text-foreground">
                <FieldGroup>
                    <Field>
                        <FieldLabel>"Email"</FieldLabel>
                        <Input aria:label="GpuInput" value="designer@zenui.dev" />
                        <FieldDescription>"Primary notification email."</FieldDescription>
                    </Field>
                    <Field invalid={true}>
                        <InputGroup aria:label="GpuInputGroup">
                            <InputGroupAddon align={InputGroupAddonAlign::InlineStart}>
                                <icon glyph={zenui_icons_lucide::SEARCH} aria:hidden={true} />
                            </InputGroupAddon>
                            <InputGroupInput aria:label="GpuGroupInput" value="zenui" invalid={true} />
                            <InputGroupAddon align={InputGroupAddonAlign::InlineEnd}>
                                <InputGroupText>"⌘K"</InputGroupText>
                                <InputGroupButton aria:label="GpuGroupBtn" size={InputGroupButtonSize::Xs}>"Go"</InputGroupButton>
                            </InputGroupAddon>
                        </InputGroup>
                        <FieldError aria:label="GpuFieldError" errors={vec!["Invalid format"]} />
                    </Field>
                    <FieldSeparator>"Details"</FieldSeparator>
                    <Textarea aria:label="GpuTextarea" value="Multiline GPU text surface" rows={2u16} />
                    <view class="flex flex-row items-center gap-4 bg-transparent">
                        <NativeSelect context={sel_ctx} size={NativeSelectSize::Default} class="w-44">
                            <NativeSelectOption context={sel_ctx} value="active" label="Active" />
                            <NativeSelectOption context={sel_ctx} value="paused" label="Paused" />
                        </NativeSelect>
                        <NativeSelect context={sel_sm_ctx} size={NativeSelectSize::Sm} class="w-40">
                            <NativeSelectOption context={sel_sm_ctx} value="pro" label="Pro Tier" />
                        </NativeSelect>
                    </view>
                </FieldGroup>
            </view>
        }
    })
    .expect("mount batch3b GPU fixture");

    let snap = app.presentation().expect("snapshot");
    let targets = [
        "GpuInput",
        "GpuInputGroup",
        "GpuFieldError",
        "GpuTextarea",
        "GpuNativeSelect",
        "GpuNativeSelectSm",
    ];
    let viewport = Viewport::new(600.0, 440.0, 1.0).expect("viewport");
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
            .expect("build batch3b scene");
        let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 600, 440);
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
                rect.width >= 20.0 && rect.height >= 14.0,
                "{name}/{label} must have visible layout rect: {rect:?}"
            );
            let x0 = rect.x.max(0.0) as u32;
            let y0 = rect.y.max(0.0) as u32;
            let x1 = rect.right().min(600.0) as u32;
            let y1 = rect.bottom().min(440.0) as u32;
            let mut non_bg = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if px.at(x, y) != bg_pixel {
                        non_bg += 1;
                    }
                }
            }
            assert!(
                non_bg > 16,
                "{name}/{label} must paint visible pixels (got {non_bg} non-bg pixels in {rect:?})"
            );
        }
    }

    assert_ne!(
        light_bg, dark_bg,
        "Light and Dark themes must paint distinct backgrounds"
    );
}
