//! 验收：反馈与展示组件经场景派生的中立辅助功能树与关键布局几何。
//!
//! 组件只发布快照语义；`accessibility::build` 从同一份快照与场景派生
//! ProgressBar/RangeValue、Separator/方向、Image 名称、List/Group 与装饰性跳过。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::shadcn::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, AspectRatio, Avatar,
    AvatarBadge, AvatarFallback, AvatarImage, Badge, BadgeVariant, Button, ButtonGroup,
    ButtonGroupOrientation, ButtonGroupSeparator, ButtonGroupText, ButtonVariant, Card, CardAction,
    CardContent, CardDescription, CardFooter, CardHeader, CardSize, CardTitle, Item, ItemContent,
    ItemGroup, ItemTitle, Kbd, KbdGroup, Label, Marker, MarkerContent, MarkerIcon, MarkerVariant,
    Progress, ProgressLabel, ProgressValue, Separator, Skeleton, Spinner,
};
use zenui::ui::{AvatarLoadingStatus, Image, ImageOptions, SeparatorOrientation};
use zenui_render::{
    FontAsset, InteractionPaths, Scene, SceneCache, SceneEnv, TextAssets, Viewport, accessibility,
    accessibility::{ControlType, LiveRegion},
};

fn viewport() -> Viewport {
    Viewport::new(560.0, 480.0, 1.0).expect("viewport")
}

fn sample_image_registry() -> zenui_render::ImageRegistry {
    let info = zenui_render::ImageInfo::new(4, 2)
        .expect("valid dimensions")
        .with_alpha(zenui_render::ImageAlphaMode::Straight);
    let asset = zenui_render::ImageAsset::from_pixels(info, [255u8, 0, 0, 255].repeat(8))
        .expect("valid pixels");
    zenui_render::ImageRegistry::new().with("logo", asset)
}

#[test]
fn feedback_components_publish_named_controls_and_skip_decoration() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            let label_ref = element_ref();
            let progress_label_ref = element_ref();
            view! {
                <view class="flex flex-col gap-2">
                    <Progress labelled-by={progress_label_ref} value={42.0}>
                        <ProgressLabel ref={progress_label_ref} value={42.0}>"Upload"</ProgressLabel>
                        <ProgressValue value={42.0} />
                    </Progress>
                    <Spinner />
                    <Spinner aria:label="HiddenSpinner" aria:hidden={true} />
                    <Separator orientation={SeparatorOrientation::Vertical} />
                    <Separator decorative={true} />
                    <Avatar status={AvatarLoadingStatus::Loaded}>
                        <AvatarImage src="logo" alt="Ada Lovelace" status={AvatarLoadingStatus::Loaded} />
                        <AvatarFallback status={AvatarLoadingStatus::Loaded}>"AL"</AvatarFallback>
                    </Avatar>
                    <Skeleton class="h-4 w-32" />
                    <Badge aria:label="3 unread" variant={BadgeVariant::Default}>"3"</Badge>
                    <Alert>
                        <icon glyph={zenui_icons_lucide::CIRCLE_ALERT} />
                        <AlertTitle>"Sync failed"</AlertTitle>
                        <AlertDescription>"Retry soon."</AlertDescription>
                    </Alert>
                    <KbdGroup>
                        <Kbd>"Ctrl"</Kbd>
                        <Kbd>"K"</Kbd>
                    </KbdGroup>
                    <Label ref={label_ref}>"Workspace Email"</Label>
                    <text-input labelled-by={label_ref} />
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let mut cache = SceneCache::new();
    let env = SceneEnv::default().with_images(sample_image_registry());
    let scene = Scene::build_cached(
        &snapshot,
        viewport(),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let tree = accessibility::build(&snapshot, &scene, "Feedback", true);

    let progress_bars = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::ProgressBar)
        .collect::<Vec<_>>();
    assert_eq!(
        progress_bars.len(),
        1,
        "determinate progress bar is present"
    );
    let upload = progress_bars[0];
    assert_eq!(upload.name(), "Upload");
    let range = upload.range_value().expect("determinate range");
    assert_eq!(range.value(), 42.0);
    assert_eq!(range.min(), 0.0);
    assert_eq!(range.max(), 100.0);
    assert!(
        range.read_only(),
        "progress has no input action, so the range is read-only"
    );
    assert!(
        tree.find_name("42%").is_none(),
        "ProgressValue sets aria-hidden=true so screen readers do not duplicate RangeValue"
    );

    let spinner = tree.find_name("Loading").expect("default spinner status");
    assert_eq!(spinner.control_type(), ControlType::StatusBar);
    assert_eq!(spinner.live_region(), Some(LiveRegion::Polite));
    assert!(
        tree.find_name("HiddenSpinner").is_none(),
        "aria:hidden Spinner must be skipped from accessibility tree"
    );

    let alert = tree
        .find_name("Sync failed Retry soon.")
        .expect("alert live region");
    assert_eq!(alert.control_type(), ControlType::Pane);
    assert_eq!(alert.live_region(), Some(LiveRegion::Assertive));

    assert_eq!(
        tree.find_name("Ctrl").expect("Ctrl kbd").control_type(),
        ControlType::Text
    );
    assert_eq!(
        tree.find_name("K").expect("K kbd").control_type(),
        ControlType::Text
    );

    let input = tree
        .iter()
        .find(|n| n.control_type() == ControlType::Edit)
        .expect("labelled text input");
    assert_eq!(input.name(), "Workspace Email");

    let separators = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::Separator)
        .collect::<Vec<_>>();
    assert_eq!(separators.len(), 1, "the decorative separator is skipped");
    assert_eq!(
        separators[0].orientation(),
        Some(SnapshotOrientation::Vertical)
    );

    let images = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::Image)
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 1, "loaded AvatarImage publishes Image role");
    assert_eq!(images[0].name(), "Ada Lovelace");
    assert!(
        tree.find_name("AL").is_none(),
        "loaded Avatar hides AvatarFallback from accessibility tree"
    );

    assert!(
        tree.iter().all(|node| node.role() != Some(Role::Spacer)),
        "skeletons and decorative separators stay hidden from assistive tech"
    );
    assert!(tree.find_name("3 unread").is_some(), "badge names survive");
}

#[test]
fn card_and_alert_auto_grid_geometry_and_destructive_descendant_tint_resolve_cleanly() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-col gap-4 p-4 w-full">
                    <Card aria:label="GeoCard" size={CardSize::Default} class="w-[360px]">
                        <CardHeader aria:label="GeoCardHeader">
                            <CardTitle aria:label="GeoCardTitle">"Card Heading"</CardTitle>
                            <CardDescription aria:label="GeoCardDesc">"Subtitle"</CardDescription>
                            <CardAction aria:label="GeoCardAction">
                                <Button>"Edit"</Button>
                            </CardAction>
                        </CardHeader>
                        <CardContent>"Body"</CardContent>
                        <CardFooter>"Footer"</CardFooter>
                    </Card>
                    <Alert aria:label="GeoAlert" variant={AlertVariant::Destructive} class="w-[360px]">
                        <icon aria:label="GeoAlertIcon" glyph={zenui_icons_lucide::CIRCLE_ALERT} />
                        <AlertTitle aria:label="GeoAlertTitle">"Error title"</AlertTitle>
                        <AlertDescription aria:label="GeoAlertDesc">"Error details"</AlertDescription>
                        <AlertAction aria:label="GeoAlertAction">
                            <Button>"Undo"</Button>
                        </AlertAction>
                    </Alert>
                </view>
            }
        })
        .expect("mount card & alert geometry fixture");

    let snap = runtime.presentation().expect("snapshot");
    let env = SceneEnv::default().with_theme(zenui::style::theme::Theme::light());
    let scene = Scene::build_with(&snap, viewport(), &env, &InteractionPaths::default())
        .expect("build scene");

    let rect_of = |label: &str| {
        let id = snap.find_label(label).expect(label).id();
        scene.node(id).expect(label).rect()
    };

    let title_r = rect_of("GeoCardTitle");
    let action_r = rect_of("GeoCardAction");
    assert!(
        action_r.x > title_r.x + 40.0,
        "CardAction must sit in column 2 to the right of CardTitle: title={title_r:?}, action={action_r:?}"
    );
    assert!(
        (action_r.y - title_r.y).abs() < 4.0,
        "CardAction must align with row 1 of CardHeader: title={title_r:?}, action={action_r:?}"
    );

    let alert_icon_r = rect_of("GeoAlertIcon");
    let alert_title_r = rect_of("GeoAlertTitle");
    let alert_desc_r = rect_of("GeoAlertDesc");
    assert!(
        alert_title_r.x > alert_icon_r.right(),
        "AlertTitle must land in column 2 after leading icon: icon={alert_icon_r:?}, title={alert_title_r:?}"
    );
    assert!(
        alert_desc_r.x > alert_icon_r.right() && alert_desc_r.y >= alert_title_r.bottom(),
        "AlertDescription must land in column 2 row 2 below AlertTitle: icon={alert_icon_r:?}, title={alert_title_r:?}, desc={alert_desc_r:?}"
    );

    let desc_id = snap.find_label("GeoAlertDesc").expect("desc").id();
    let desc_color = scene
        .node(desc_id)
        .expect("desc node")
        .computed_style()
        .text
        .color;
    let muted_fg = zenui::style::theme::Theme::light()
        .color(zenui::style::token::ColorToken::MutedForeground)
        .expect("muted fg");
    assert_ne!(
        desc_color.0, muted_fg,
        "Destructive AlertDescription must override text-muted-foreground with destructive/90"
    );
}

#[test]
fn kbd_shapes_with_app_text_assets_and_label_matches_boolean_data_disabled_end_to_end() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <view class="flex flex-col gap-3 p-4">
                    <KbdGroup>
                        <Kbd aria:label="AssetKbdCtrl">"Ctrl"</Kbd>
                        <Kbd aria:label="AssetKbdK">"K"</Kbd>
                    </KbdGroup>

                    <view class="group" data:disabled={true}>
                        <Label aria:label="BoolGroupLabel">"Group Field"</Label>
                    </view>

                    <view class="flex flex-row gap-2">
                        <Button
                            class="peer"
                            disabled={true}
                            focusable_when_disabled={true}
                        >
                            "Soft Disabled Peer"
                        </Button>
                        <Label aria:label="SoftPeerLabel">"Peer Field"</Label>
                    </view>
                </view>
            }
        })
        .expect("mount kbd & boolean data-disabled label fixture");

    let snap = runtime.presentation().expect("snapshot");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(zenui_test_support::TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("tuffy text assets");
    let env = SceneEnv::default().with_theme(zenui::style::theme::Theme::light());
    let scene = Scene::build_cached(
        &snap,
        viewport(),
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene with non-system-fallback TextAssets builds cleanly");

    for (kbd_label, expected_text) in [("AssetKbdCtrl", "Ctrl"), ("AssetKbdK", "K")] {
        let kbd_el = snap.find_label(kbd_label).expect(kbd_label);
        let node = scene.node(kbd_el.id()).expect("kbd scene node");
        assert!(
            !node.text().is_empty(),
            "Kbd `{expected_text}` must shape non-empty glyph runs under system_fallback=false TextAssets"
        );
        assert!(
            node.text()
                .iter()
                .all(|run| run.font().data.as_ref() == zenui_test_support::TUFFY),
            "Kbd `{expected_text}` must shape with the registered TextAssets font"
        );
    }

    let group_label_id = snap.find_label("BoolGroupLabel").expect("group label").id();
    let group_label_style = scene
        .node(group_label_id)
        .expect("group label node")
        .computed_style();
    assert!(
        (group_label_style.paint.opacity.to_f64() - 0.5).abs() < 1e-4,
        "group boolean data:disabled={{true}} must dim shadcn Label via group-data-[disabled=]"
    );

    let peer_label_id = snap.find_label("SoftPeerLabel").expect("peer label").id();
    let peer_label_style = scene
        .node(peer_label_id)
        .expect("peer label node")
        .computed_style();
    assert!(
        (peer_label_style.paint.opacity.to_f64() - 0.5).abs() < 1e-4,
        "soft-disabled peer Button (data-disabled=\"\") must dim shadcn Label via peer-data-[disabled=]"
    );
    assert_eq!(
        peer_label_style.props.cursor,
        zenui::style::cascade::CursorVal::NotAllowed
    );
}

#[test]
fn image_and_avatar_images_publish_names_without_exposing_content() {
    #[component]
    fn AvatarLifecycleProbe() -> MountResult<MountPlan> {
        let status = signal(AvatarLoadingStatus::Loading);
        view! {
            <view class="flex flex-col gap-2">
                <Image
                    source="logo"
                    alt="Company logo"
                    options={ImageOptions::default()
                        .width(px(32.0))
                        .height(px(32.0))}
                />
                <Image
                    source="logo"
                    alt=""
                    options={ImageOptions::default().decorative()}
                />
                <Avatar status={status}>
                    <AvatarImage src="logo" alt="Reactive Ada" status={status} />
                    <AvatarFallback status={status}>"RA"</AvatarFallback>
                    <AvatarBadge />
                </Avatar>
                <Avatar>
                    <AvatarImage src="logo" alt="Static Default Ada" />
                    <AvatarFallback>"SDA"</AvatarFallback>
                </Avatar>
                <Avatar>
                    <AvatarFallback>"RFA"</AvatarFallback>
                    <AvatarImage src="logo" alt="Reverse Default Ada" />
                </Avatar>
                <button aria:label="load-ok" on:click={move || status.set(AvatarLoadingStatus::Loaded)}>"ok"</button>
                <button aria:label="load-err" on:click={move || status.set(AvatarLoadingStatus::Error)}>"err"</button>
            </view>
        }
    }

    let mut runtime = Runtime::new();
    runtime
        .mount(|| view! { <AvatarLifecycleProbe /> })
        .expect("mount");
    let env = SceneEnv::default().with_images(sample_image_registry());

    // 1. Loading 状态：AvatarImage 隐藏（不在 a11y 树中），AvatarFallback "RA" 在树中。
    let snap = runtime.presentation().expect("loading snap");
    let scene = Scene::build_with(&snap, viewport(), &env, &InteractionPaths::default())
        .expect("loading scene");
    let tree = accessibility::build(&snap, &scene, "Images", true);
    assert_eq!(
        tree.find_name("Company logo").expect("logo").control_type(),
        ControlType::Image
    );
    assert!(
        tree.find_name("Reactive Ada").is_none(),
        "Loading AvatarImage must stay hidden from accessibility tree"
    );
    assert!(
        tree.find_name("RA").is_some(),
        "Loading AvatarFallback initials must appear in accessibility tree"
    );
    assert_eq!(
        tree.find_name("Static Default Ada")
            .expect("static AvatarImage without explicit status")
            .control_type(),
        ControlType::Image
    );
    assert!(
        tree.find_name("SDA").is_none(),
        "static Avatar with loaded AvatarImage must auto-hide sibling AvatarFallback even when status is omitted"
    );
    assert_eq!(
        tree.find_name("Reverse Default Ada")
            .expect("reverse-order static AvatarImage")
            .control_type(),
        ControlType::Image
    );
    assert!(
        tree.find_name("RFA").is_none(),
        "reverse-order AvatarFallback immediately before loaded AvatarImage must also auto-hide"
    );
    assert!(
        tree.find_name("logo").is_none(),
        "registry key is never exposed as accessible name"
    );

    // 2. Loaded 状态：AvatarImage 显现为 ControlType::Image，AvatarFallback "RA" 退出树。
    runtime.click_label("load-ok").expect("mark loaded");
    let snap = runtime.presentation().expect("loaded snap");
    let scene = Scene::build_with(&snap, viewport(), &env, &InteractionPaths::default())
        .expect("loaded scene");
    let tree = accessibility::build(&snap, &scene, "Images", true);
    assert_eq!(
        tree.find_name("Reactive Ada")
            .expect("loaded avatar image")
            .control_type(),
        ControlType::Image
    );
    assert!(
        tree.find_name("RA").is_none(),
        "Loaded Avatar must hide AvatarFallback from accessibility tree"
    );

    // 3. Error 状态：重新隐藏 AvatarImage 并恢复 AvatarFallback。
    runtime.click_label("load-err").expect("mark error");
    let snap = runtime.presentation().expect("error snap");
    let scene = Scene::build_with(&snap, viewport(), &env, &InteractionPaths::default())
        .expect("error scene");
    let tree = accessibility::build(&snap, &scene, "Images", true);
    assert!(tree.find_name("Reactive Ada").is_none());
    assert!(tree.find_name("RA").is_some());
}

#[test]
fn batch2_aspect_ratio_button_group_item_marker_and_reactive_progress_geometry_and_a11y() {
    #[component]
    fn Batch2SceneProbe() -> MountResult<MountPlan> {
        let reading: Signal<Option<f64>> = signal(Some(65.0));
        let prog_label = element_ref();
        view! {
            <view class="flex flex-col gap-4 p-4 w-full">
                <AspectRatio aria:label="WideBox" ratio={16.0 / 9.0} class="w-[320px] bg-muted" />

                <ButtonGroup aria:label="ActionGroup" orientation={ButtonGroupOrientation::Horizontal}>
                    <ButtonGroupText aria:label="PrefixText">"https://"</ButtonGroupText>
                    <Button aria:label="MidBtn" variant={ButtonVariant::Outline}>"Mid"</Button>
                    <ButtonGroupSeparator />
                    <Button aria:label="LastBtn" variant={ButtonVariant::Outline}>"Go"</Button>
                </ButtonGroup>

                <Progress labelled-by={prog_label} value={reading} class="w-[320px]">
                    <ProgressLabel ref={prog_label} value={reading}>"Sync Progress"</ProgressLabel>
                    <ProgressValue value={reading} />
                </Progress>
                <button aria:label="set-indet" on:click={move || reading.set(None)}>"indet"</button>

                <ItemGroup aria:label="FeatureList">
                    <Item>
                        <ItemContent>
                            <ItemTitle>"Row One"</ItemTitle>
                        </ItemContent>
                    </Item>
                </ItemGroup>

                <Marker variant={MarkerVariant::Separator}>
                    <MarkerIcon aria:label="HiddenMarkerIcon"><icon glyph={zenui_icons_lucide::STAR} /></MarkerIcon>
                    <MarkerContent>"Divider Title"</MarkerContent>
                </Marker>

                <view class="flex flex-row items-center gap-4">
                    <text>"Docs"</text>
                    <Separator aria:label="AutoRowVertSep" orientation={SeparatorOrientation::Vertical} />
                    <text>"API"</text>
                </view>
            </view>
        }
    }

    let mut runtime = Runtime::new();
    runtime
        .mount(|| view! { <Batch2SceneProbe /> })
        .expect("mount batch2 scene probe");
    let env = SceneEnv::default().with_theme(zenui::style::theme::Theme::light());

    let snap = runtime.presentation().expect("snap");
    let scene = Scene::build_with(&snap, viewport(), &env, &InteractionPaths::default())
        .expect("build scene");

    // 1. AspectRatio 16/9 几何：w=320 => h ≈ 180。
    let wide_rect = scene
        .node(snap.find_label("WideBox").expect("WideBox").id())
        .expect("WideBox node")
        .rect();
    assert!(
        (wide_rect.width - 320.0).abs() < 1.0 && (wide_rect.height - 180.0).abs() < 2.0,
        "AspectRatio(16/9) with w-[320px] must resolve ~320x180, got {wide_rect:?}"
    );

    // 2. ButtonGroup 水平拼缝：MidBtn 左边框归零且左右圆角归零，LastBtn 保留右侧圆角。
    let mid_style = scene
        .node(snap.find_label("MidBtn").expect("MidBtn").id())
        .expect("MidBtn node")
        .computed_style();
    assert!(mid_style.layout.border_width.left.to_f64_px().abs() < 0.05);
    let last_style = scene
        .node(snap.find_label("LastBtn").expect("LastBtn").id())
        .expect("LastBtn node")
        .computed_style();
    assert!(last_style.layout.border_width.left.to_f64_px().abs() < 0.05);
    assert!(
        matches!(
            last_style.paint.border_radius.top_right,
            zenui::style::cascade::LengthPercentage::Px(px) if px.to_f64_px() > 4.0
        ),
        "last Button in ButtonGroup must preserve its trailing outer radius"
    );

    // 2.5 无固定高度 flex 行内的垂直 Separator 必须借 self-stretch 拉满行高而非坍缩为 0px。
    let vsep_rect = scene
        .node(
            snap.find_label("AutoRowVertSep")
                .expect("AutoRowVertSep")
                .id(),
        )
        .expect("AutoRowVertSep node")
        .rect();
    assert!(
        (vsep_rect.width - 1.0).abs() < 0.5 && vsep_rect.height >= 12.0,
        "vertical Separator in an auto-height flex row must stretch to row height, got {vsep_rect:?}"
    );

    // 3. 无障碍树：ProgressBar (determinate 65%)、Group、List、MarkerIcon aria-hidden 跳过。
    let tree = accessibility::build(&snap, &scene, "Batch2", true);
    let pb = tree
        .iter()
        .find(|n| n.control_type() == ControlType::ProgressBar)
        .expect("ProgressBar");
    assert_eq!(pb.name(), "Sync Progress");
    let range = pb.range_value().expect("determinate range");
    assert_eq!(range.value(), 65.0);
    assert!(range.read_only());
    assert!(
        tree.find_name("65%").is_none(),
        "ProgressValue aria-hidden must suppress duplicate percentage text"
    );
    assert_eq!(
        tree.find_name("ActionGroup")
            .expect("ButtonGroup")
            .control_type(),
        ControlType::Group
    );
    assert_eq!(
        tree.find_name("FeatureList")
            .expect("ItemGroup")
            .control_type(),
        ControlType::List
    );
    assert!(
        tree.find_name("HiddenMarkerIcon").is_none(),
        "MarkerIcon aria-hidden must skip decorative icon wrapper"
    );

    // 4. 切换 Progress 到 indeterminate：RangeValue 消失且 indeterminate=true。
    runtime.click_label("set-indet").expect("set indeterminate");
    let indet_snap = runtime.presentation().expect("indet snap");
    let indet_scene =
        Scene::build_with(&indet_snap, viewport(), &env, &InteractionPaths::default())
            .expect("indet scene");
    let indet_tree = accessibility::build(&indet_snap, &indet_scene, "Batch2", true);
    let pb = indet_tree
        .iter()
        .find(|n| n.control_type() == ControlType::ProgressBar)
        .expect("indeterminate ProgressBar");
    assert_eq!(pb.range_value(), None);
    assert_eq!(pb.indeterminate(), Some(true));
}
