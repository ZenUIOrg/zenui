//! Batch 3B（焦点环不遮挡描述、`Input`、`Textarea`、`InputGroup`、`Field`、`NativeSelect`）
//! 场景几何、容器查询响应式、LTR/RTL 镜像与非重叠布局回归。

use zenui::prelude::*;
use zenui::shadcn::{
    Field, FieldContent, FieldDescription, FieldError, FieldGroup, FieldLabel, FieldOrientation,
    FieldTitle, Input, InputGroup, InputGroupAddon, InputGroupAddonAlign, InputGroupInput,
    InputGroupText, NativeSelect, NativeSelectOption, NativeSelectSize, Textarea,
};
use zenui::ui::{
    DateRangePicker, DateRangePickerOptions, DateRangeValue, NativeSelectContext, TextField,
    TextFieldOptions, TextFieldValue,
};
use zenui_render::{Direction, InteractionPaths, Scene, SceneEnv, Viewport};

#[test]
fn issue_722_legacy_field_and_date_range_focus_ring_clears_description_at_100_and_150_scale() {
    let mut app = Runtime::new();

    app.mount(move || {
        let scale = signal(String::from("16px"));
        view! {
            <view style:--font-size-root={scale} class="w-[520px] p-4 flex flex-col gap-6 bg-background">
                <TextField
                    label="Account Email"
                    value={TextFieldValue::from("dev@zenui.dev")}
                    on_input={|_: String| {}}
                    options={TextFieldOptions::new().description("Helper text must stay clear of the focus ring.")}
                />
                <DateRangePicker
                    label="Billing Window"
                    range={DateRangeValue::Uncontrolled(None)}
                    on_change={|_, _| {}}
                    options={DateRangePickerOptions::new().description("Start and end dates.")}
                />
                <button aria:label="Scale100" on:click={move |_| scale.set(String::from("16px"))}>"100"</button>
                <button aria:label="Scale150" on:click={move |_| scale.set(String::from("24px"))}>"150"</button>
            </view>
        }
    })
    .expect("mount legacy fields");

    let vp = Viewport::new(560.0, 480.0, 1.0).expect("viewport");
    for (btn, root_px, min_gap) in [
        ("Scale100", "16px", 7.5_f32),
        ("Scale150", "24px", 11.5_f32),
    ] {
        app.click_label(btn).expect("set scale");
        let snap = app.presentation().expect("snap");
        let inputs: Vec<_> = snap
            .elements()
            .filter(|el| el.tag() == "text-input")
            .collect();
        assert!(
            inputs.len() >= 2,
            "expected TextField + DateRangePicker inputs"
        );
        let tf_input = inputs[0].id();
        let tf_desc = snap
            .elements()
            .find(|el| el.tag() == "text" && el.text().contains("Helper text must stay clear"))
            .expect("tf desc")
            .id();
        let dr_start = inputs[1].id();
        let dr_desc = snap
            .elements()
            .find(|el| el.tag() == "text" && el.text().contains("Start and end dates."))
            .expect("dr desc")
            .id();

        app.focus_node(tf_input).expect("focus tf");
        let focused_tf_snap = app.presentation().expect("focused tf snap");
        let fv_env = SceneEnv::default().with_focus_visible(true);
        let scene = Scene::build_with(&focused_tf_snap, vp, &fv_env, &InteractionPaths::default())
            .expect("scene");
        let input_node = scene.node(tf_input).expect("input node");
        let desc_rect = scene.node(tf_desc).expect("desc node").rect();
        let gap = input_node.rect().y - desc_rect.bottom();
        assert!(
            gap >= min_gap,
            "root={root_px}: TextField gap ({gap}px) must stay >= {min_gap}px so 3px focus ring never overlaps description"
        );
        assert_eq!(
            input_node.computed_style().paint.outline_style,
            zenui::style::cascade::BorderStyleVal::None,
            "TextField must replace outline-offset-2 with outline-none + focus-visible:ring-3"
        );
        assert!(
            !input_node
                .computed_style()
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "focused TextField must emit visible ring-3 box-shadow"
        );

        app.focus_node(dr_start).expect("focus dr start");
        let focused_dr_snap = app.presentation().expect("focused dr snap");
        let dr_scene =
            Scene::build_with(&focused_dr_snap, vp, &fv_env, &InteractionPaths::default())
                .expect("dr scene");
        let dr_in = dr_scene.node(dr_start).expect("dr start node");
        let dr_desc_rect = dr_scene.node(dr_desc).expect("dr desc node").rect();
        let dr_gap = dr_in.rect().y - dr_desc_rect.bottom();
        assert!(
            dr_gap >= min_gap,
            "root={root_px}: DateRangePicker gap ({dr_gap}px) must stay >= {min_gap}px"
        );
        assert!(
            !dr_in
                .computed_style()
                .paint
                .box_shadow
                .as_deref()
                .unwrap_or(&[])
                .is_empty(),
            "focused DateRangePicker start input must emit visible ring-3 box-shadow"
        );
    }
}

#[test]
fn input_textarea_input_group_field_responsive_and_native_select_geometry_and_rtl() {
    let mut app = Runtime::new();

    app.mount(move || {
        let dir_str = signal(String::from("ltr"));
        let sel_default = NativeSelectContext::builder("todo")
            .aria_label("SelDefault")
            .open(true)
            .build();
        let sel_sm = NativeSelectContext::builder("done")
            .aria_label("SelSm")
            .build();
        view! {
            <view dir={dir_str} class="w-[640px] h-[720px] p-4 flex flex-col gap-4 bg-background">
                <button aria:label="DirRtl" on:click={move |_| dir_str.set(String::from("rtl"))}>"rtl"</button>
                <Input aria:label="GeomInput" value="abc" />
                <Textarea aria:label="GeomArea2" value="a" rows={2u16} />
                <Textarea aria:label="GeomArea5" value="a" rows={5u16} />

                <view class="w-[320px]">
                    <InputGroup aria:label="GeomGroup">
                        <InputGroupAddon aria:label="GeomStart" align={InputGroupAddonAlign::InlineStart}>
                            <InputGroupText>"$"</InputGroupText>
                        </InputGroupAddon>
                        <InputGroupInput aria:label="GeomCtrl" value="42" />
                        <InputGroupAddon aria:label="GeomEnd" align={InputGroupAddonAlign::InlineEnd}>
                            <InputGroupText>"USD"</InputGroupText>
                        </InputGroupAddon>
                    </InputGroup>
                </view>

                <view class="w-[320px]">
                    <FieldGroup>
                        <Field aria:label="NarrowRespField" orientation={FieldOrientation::Responsive}>
                            <FieldContent>
                                <FieldTitle>"Narrow"</FieldTitle>
                                <FieldDescription>"Stacked below @md/field-group."</FieldDescription>
                            </FieldContent>
                            <Input aria:label="NarrowRespInput" value="v" />
                        </Field>
                    </FieldGroup>
                </view>

                <view class="w-[520px]">
                    <FieldGroup>
                        <Field aria:label="WideRespField" orientation={FieldOrientation::Responsive}>
                            <FieldContent>
                                <FieldTitle>"Wide"</FieldTitle>
                                <FieldDescription>"Horizontal at >= 448px."</FieldDescription>
                            </FieldContent>
                            <Input aria:label="WideRespInput" value="v" />
                        </Field>
                        <FieldLabel>"Error Check"</FieldLabel>
                        <FieldError aria:label="GeomErr" errors={vec!["Must not be empty"]} />
                    </FieldGroup>
                </view>

                <view class="flex flex-row items-center gap-4">
                    <NativeSelect context={sel_default} size={NativeSelectSize::Default} class="w-48">
                        <NativeSelectOption context={sel_default} value="todo" label="Todo" />
                        <NativeSelectOption context={sel_default} value="done" label="Done" />
                    </NativeSelect>
                    <NativeSelect context={sel_sm} size={NativeSelectSize::Sm} class="w-40">
                        <NativeSelectOption context={sel_sm} value="done" label="Done" />
                    </NativeSelect>
                </view>
            </view>
        }
    })
    .expect("mount geometry fixture");

    let vp = Viewport::new(680.0, 760.0, 1.0).expect("viewport");
    let ltr_snap = app.presentation().expect("ltr snap");
    let ltr_scene = Scene::build_with(
        &ltr_snap,
        vp,
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("ltr scene");

    // 1. Input keeps exact 32px height (grow-0 prevents vertical flex-col stretching); Textarea rows=5 > rows=2 >= 64px.
    let inp_h = ltr_scene
        .node(ltr_snap.find_label("GeomInput").expect("inp").id())
        .expect("inp node")
        .rect()
        .height;
    assert!(
        (inp_h - 32.0).abs() < 1.0,
        "Input height must stay 32px, got {inp_h}"
    );
    let area2_h = ltr_scene
        .node(ltr_snap.find_label("GeomArea2").expect("a2").id())
        .expect("a2 node")
        .rect()
        .height;
    let area5_h = ltr_scene
        .node(ltr_snap.find_label("GeomArea5").expect("a5").id())
        .expect("a5 node")
        .rect()
        .height;
    assert!(
        area2_h >= 63.5,
        "Textarea min-h-16 must be >= 64px, got {area2_h}"
    );
    assert!(
        area5_h > area2_h + 20.0,
        "Textarea rows=5 ({area5_h}) must be taller than rows=2 ({area2_h})"
    );

    // 2. Field(Responsive) @container/field-group: narrow (<448px) stacks vertically, wide (>=448px) aligns horizontally!
    let narrow_field = ltr_snap.find_label("NarrowRespField").expect("narrow").id();
    let narrow_in = ltr_snap
        .find_label("NarrowRespInput")
        .expect("narrow in")
        .id();
    let narrow_rect = ltr_scene.node(narrow_field).expect("narrow rect").rect();
    let narrow_in_rect = ltr_scene.node(narrow_in).expect("narrow in rect").rect();
    assert!(
        narrow_in_rect.y > narrow_rect.y + 20.0,
        "narrow Responsive Field must stack input below label: field={narrow_rect:?}, input={narrow_in_rect:?}"
    );

    let wide_field = ltr_snap.find_label("WideRespField").expect("wide").id();
    let wide_in = ltr_snap.find_label("WideRespInput").expect("wide in").id();
    let wide_rect = ltr_scene.node(wide_field).expect("wide rect").rect();
    let wide_in_rect = ltr_scene.node(wide_in).expect("wide in rect").rect();
    assert!(
        wide_in_rect.x > wide_rect.x + 120.0,
        "wide Responsive Field (>=448px) must place input beside content horizontally: field={wide_rect:?}, input={wide_in_rect:?}"
    );

    // 3. NativeSelect Default (32px) vs Sm (28px), plus open listbox overlay below trigger.
    let sel_def_id = ltr_snap.find_label("SelDefault").expect("sel def").id();
    let sel_sm_id = ltr_snap.find_label("SelSm").expect("sel sm").id();
    let def_rect = ltr_scene.node(sel_def_id).expect("def rect").rect();
    let sm_rect = ltr_scene.node(sel_sm_id).expect("sm rect").rect();
    assert!((def_rect.height - 32.0).abs() < 1.0);
    assert!((sm_rect.height - 28.0).abs() < 1.0);
    let popup_el = ltr_snap
        .elements()
        .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("native-select-popup"))
        .expect("open popup");
    let popup_rect = ltr_scene.node(popup_el.id()).expect("popup node").rect();
    assert!(
        popup_rect.width >= 150.0 && popup_rect.height > 40.0,
        "open NativeSelect popup must have non-collapsed bounds: {popup_rect:?}"
    );

    // 4. InputGroup & NativeSelect chevron RTL mirroring.
    let ltr_start = ltr_scene
        .node(ltr_snap.find_label("GeomStart").expect("s").id())
        .expect("s")
        .rect();
    let ltr_end = ltr_scene
        .node(ltr_snap.find_label("GeomEnd").expect("e").id())
        .expect("e")
        .rect();
    assert!(
        ltr_start.x < ltr_end.x,
        "LTR InlineStart must sit left of InlineEnd"
    );
    let ltr_wrap_el = ltr_snap
        .elements()
        .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("native-select-wrapper"))
        .expect("ltr wrapper");
    let ltr_icon_el = ltr_wrap_el
        .children()
        .filter_map(|n| n.as_element())
        .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("native-select-icon"))
        .expect("ltr chevron");
    let ltr_wrap_rect = ltr_scene.node(ltr_wrap_el.id()).expect("wrap").rect();
    let ltr_icon_rect = ltr_scene.node(ltr_icon_el.id()).expect("icon").rect();
    assert!(
        ltr_icon_rect.x + ltr_icon_rect.width * 0.5 > ltr_wrap_rect.x + ltr_wrap_rect.width * 0.5,
        "LTR NativeSelect chevron must sit in the right half of its wrapper: wrap={ltr_wrap_rect:?}, icon={ltr_icon_rect:?}"
    );

    app.click_label("DirRtl").expect("switch rtl");
    let rtl_snap = app.presentation().expect("rtl snap");
    let rtl_env = SceneEnv::default().with_direction(Direction::Rtl);
    let rtl_scene = Scene::build_with(&rtl_snap, vp, &rtl_env, &InteractionPaths::default())
        .expect("rtl scene");
    let rtl_start = rtl_scene
        .node(rtl_snap.find_label("GeomStart").expect("s").id())
        .expect("s")
        .rect();
    let rtl_end = rtl_scene
        .node(rtl_snap.find_label("GeomEnd").expect("e").id())
        .expect("e")
        .rect();
    assert!(
        rtl_start.x > rtl_end.x,
        "RTL InlineStart must mirror right of InlineEnd: start={rtl_start:?}, end={rtl_end:?}"
    );
    let rtl_wrap_el = rtl_snap
        .elements()
        .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("native-select-wrapper"))
        .expect("rtl wrapper");
    let rtl_icon_el = rtl_wrap_el
        .children()
        .filter_map(|n| n.as_element())
        .find(|el| el.attr("data-slot").and_then(|a| a.as_text()) == Some("native-select-icon"))
        .expect("rtl chevron");
    let rtl_wrap_rect = rtl_scene.node(rtl_wrap_el.id()).expect("wrap").rect();
    let rtl_icon_rect = rtl_scene.node(rtl_icon_el.id()).expect("icon").rect();
    assert!(
        rtl_icon_rect.x + rtl_icon_rect.width * 0.5 < rtl_wrap_rect.x + rtl_wrap_rect.width * 0.5,
        "RTL NativeSelect chevron must mirror to the left half of its wrapper: wrap={rtl_wrap_rect:?}, icon={rtl_icon_rect:?}"
    );
}
