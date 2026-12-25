//! 验收：反馈与展示组件经场景派生的中立辅助功能树。
//!
//! 组件只发布快照语义；`accessibility::build` 从同一份快照与场景派生
//! ProgressBar/RangeValue、Separator/方向、Image 名称与装饰性跳过。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::presentation::SnapshotOrientation;
use zenui::shadcn::{
    Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, Badge, BadgeVariant, Button,
    Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader, CardSize, CardTitle,
    Kbd, KbdGroup, Label, Skeleton, Spinner,
};
use zenui::ui::{
    Avatar, AvatarImageState, AvatarOptions, Image, ImageOptions, Progress, ProgressOptions,
    Separator, SeparatorOptions, SeparatorOrientation,
};
use zenui_render::{
    FontAsset, InteractionPaths, Scene, SceneCache, SceneEnv, TextAssets, Viewport, accessibility,
    accessibility::{ControlType, LiveRegion},
};

fn viewport() -> Viewport {
    Viewport::new(520.0, 420.0, 1.0).expect("viewport")
}

#[test]
fn feedback_components_publish_named_controls_and_skip_decoration() {
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            let label_ref = element_ref();
            view! {
                <view class="flex flex-col gap-2">
                    <Progress
                        label="Upload"
                        value={42.0}
                        options={ProgressOptions::default().show_value(true)}
                    />
                    <Spinner />
                    <Spinner aria:label="HiddenSpinner" aria:hidden={true} />
                    <Separator
                        options={SeparatorOptions::default()
                            .orientation(SeparatorOrientation::Vertical)}
                    />
                    <Separator options={SeparatorOptions::default().decorative()} />
                    <Avatar name="Ada Lovelace" options={AvatarOptions::default()} />
                    <Skeleton class="h-4 w-32" />
                    <Badge aria:label="3 unread" variant={BadgeVariant::Default}>"3"</Badge>
                    <Alert>
                        <icon name="circle-alert" />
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
    let scene = Scene::build_cached(
        &snapshot,
        viewport(),
        &SceneEnv::default(),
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
    let upload = tree.find_name("Upload").expect("progress name");
    assert_eq!(upload.control_type(), ControlType::ProgressBar);
    let range = upload.range_value().expect("determinate range");
    assert_eq!(range.value(), 42.0);
    assert_eq!(range.min(), 0.0);
    assert_eq!(range.max(), 100.0);
    assert!(
        range.read_only(),
        "progress has no input action, so the range is read-only"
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
    assert_eq!(images.len(), 1, "the inner image leaf stays decorative");
    assert_eq!(images[0].name(), "Ada Lovelace");

    assert!(
        tree.iter().all(|node| node.role() != Some(Role::Spacer)),
        "skeletons and decorative separators stay hidden from assistive tech"
    );
    assert!(tree.find_name("3 unread").is_some(), "badge names survive");
    let percentage = tree.find_name("42%").expect("visible percentage text");
    assert_ne!(
        percentage.node_id(),
        upload.node_id(),
        "the visible percentage is a separate text node, not the bar's name"
    );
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
                        <icon aria:label="GeoAlertIcon" name="circle-alert" />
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

    // CardAction 必须落在 CardTitle 右侧同一顶部区域（2 列网格 col-start-2）。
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

    // Alert 带 icon 时自动切双列：AlertTitle 与 AlertDescription 均落在 icon 右侧第 2 列。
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

    // Destructive Alert 通过 `*:data-[slot=alert-description]:text-destructive/90` 覆盖默认 muted-foreground。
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
    let mut runtime = Runtime::new();
    runtime
        .mount(|| {
            view! {
                <view>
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
                    <Avatar name="Ada Lovelace" options={AvatarOptions::default().image("logo")} />
                    <Avatar
                        name="Loading Ada"
                        options={AvatarOptions::default()
                            .image("logo")
                            .image_state(AvatarImageState::Loading)}
                    />
                    <Avatar
                        name="Failed Ada"
                        options={AvatarOptions::default()
                            .image("logo")
                            .image_state(AvatarImageState::Failed)}
                    />
                </view>
            }
        })
        .expect("mount");
    let snapshot = runtime.presentation().expect("snapshot");
    let info = zenui_render::ImageInfo::new(4, 2)
        .expect("valid dimensions")
        .with_alpha(zenui_render::ImageAlphaMode::Straight);
    let asset = zenui_render::ImageAsset::from_pixels(info, [255u8, 0, 0, 255].repeat(8))
        .expect("valid pixels");
    let env =
        SceneEnv::default().with_images(zenui_render::ImageRegistry::new().with("logo", asset));
    let scene = Scene::build_cached(
        &snapshot,
        viewport(),
        &env,
        &InteractionPaths::default(),
        &mut SceneCache::new(),
    )
    .expect("scene");
    let tree = accessibility::build(&snapshot, &scene, "Images", true);

    let named = tree.find_name("Company logo").expect("alt names the image");
    assert_eq!(named.control_type(), ControlType::Image);
    for name in ["Ada Lovelace", "Loading Ada", "Failed Ada"] {
        let avatar = tree.find_name(name).expect("avatar name");
        assert_eq!(avatar.control_type(), ControlType::Image);
    }
    let images = tree
        .iter()
        .filter(|node| node.control_type() == ControlType::Image)
        .collect::<Vec<_>>();
    assert_eq!(
        images.len(),
        4,
        "the decorative image is skipped and avatar leaves stay decorative"
    );
    assert!(
        tree.find_name("logo").is_none(),
        "the registry key is content selection, not an accessible name"
    );
}
