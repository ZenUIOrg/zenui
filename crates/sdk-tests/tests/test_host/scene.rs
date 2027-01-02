//! 场景、命中与滚动行窗口。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::Direction;
use zenui::style::vocabulary::{PlacementAlign, PlacementSide};
use zenui::ui::{Image, ImageOptions, ImageSource};
use zenui::{Runtime, WindowSpec, view};
use zenui_demo::open_todo_window;
use zenui_render::{Cursor, Point};
use zenui_test::{
    ControlType, IconCommand, IconPath, IconRegistry, IconShape, ImageAlphaMode, ImageAsset,
    ImageInfo, ImageRegistry, ResolvedIconGlyph, TestApp,
};

fn counter_window(_: WindowCtx) -> MountResult<MountPlan> {
    let count = signal(0);
    view! {
        <view>
            <text aria:label="Count">{move || count.get().to_string()}</text>
            <button
                aria:label="Increment"
                on:click={move |_| count.set(count.get() + 1)}
            >
                "Add"
            </button>
        </view>
    }
}

#[test]
fn a_scene_projects_quantized_geometry_and_hit_tests_clicks() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), counter_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let summary = win.scene_summary().expect("scene");
    assert_eq!(summary.viewport.width, 3600, "900 logical px at quarter px");
    assert_eq!(summary.viewport.height, 2800);
    assert!(summary.nodes.iter().any(|node| node.tag == "button"));
    assert!(summary.nodes.iter().all(|node| node.path.is_some()));
    let text = summary.to_text();
    assert!(text.starts_with("viewport 3600x2800\n"));
    assert!(text.lines().any(|line| line.contains("tag=button")));
    assert!(!text.contains("NodeId"));

    let button = summary
        .nodes
        .iter()
        .find(|node| node.tag == "button")
        .expect("button geometry");
    let x = (button.rect.x as f32 + button.rect.width as f32 / 2.0) / 4.0;
    let y = (button.rect.y as f32 + button.rect.height as f32 / 2.0) / 4.0;
    win.click_at(x, y).expect("click at the button");
    assert_eq!(win.text("Count").expect("count"), "1");
}

fn direction_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="w-full">
            <view class="flex-row w-full">
                <view
                    aria:label="first"
                    style:width={once(px(40.0))}
                    style:height={once(px(10.0))}
                />
                <view
                    aria:label="second"
                    style:width={once(px(60.0))}
                    style:height={once(px(10.0))}
                />
            </view>
            <view style:height={once(px(1200.0))} />
        </view>
    }
}

#[test]
fn the_test_host_switches_scene_direction_and_the_scrollbar_side() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), direction_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");

    let (ltr_first_x, ltr_width, ltr_track_x) = {
        let mut win = app.window(window).expect("view");
        let first = win
            .snapshot()
            .expect("snapshot")
            .find_label("first")
            .expect("first")
            .id();
        let scene = win.scene().expect("scene");
        assert_eq!(scene.direction(), Direction::Ltr);
        (
            scene.node(first).expect("first geometry").rect().x,
            scene.viewport().width(),
            scene.scrollbar().expect("overflow").track().x,
        )
    };
    assert_eq!(ltr_first_x, 0.0);
    assert_eq!(ltr_track_x, ltr_width - 12.0);

    app.host_mut().set_direction(Direction::Rtl);

    let (rtl_first_x, rtl_track_x) = {
        let mut win = app.window(window).expect("view again");
        let first = win
            .snapshot()
            .expect("snapshot")
            .find_label("first")
            .expect("first")
            .id();
        let scene = win.scene().expect("scene");
        assert_eq!(scene.direction(), Direction::Rtl);
        (
            scene.node(first).expect("first geometry").rect().x,
            scene.scrollbar().expect("overflow").track().x,
        )
    };
    assert_eq!(
        rtl_first_x,
        ltr_width - 40.0,
        "the first row child starts at the right edge in RTL"
    );
    assert_eq!(rtl_track_x, 4.0, "the scrollbar moves to the left edge");
}

#[test]
fn the_accessibility_tree_uses_names_and_control_types() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), counter_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let tree = win.a11y().expect("accessibility tree");
    assert_eq!(tree.root().name(), "main");
    let button = tree.find_name("Increment").expect("the button");
    assert_eq!(button.control_type(), ControlType::Button);
    assert!(button.enabled());
    assert!(button.focusable());
    assert!(!button.offscreen());

    let count = tree.find_name("Count").expect("the count text");
    assert_eq!(count.control_type(), ControlType::Text);
    assert_eq!(count.name(), "Count");
}

fn icon_window(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex-row gap-2">
            <icon glyph={zenui::icons::CHECK} />
            <icon name="app-mark" class="w-6 h-6" />
            <icon glyph={zenui::icons::STAR} aria:label="Favourite" />
        </view>
    }
}

#[test]
fn icons_resolve_through_the_macro_and_the_test_host_registry() {
    let mut app = TestApp::new();
    app.mount_headless(|| icon_window(None)).expect("mount");
    let mark = IconShape::new([IconPath::filled([
        IconCommand::move_to(4.0, 4.0),
        IconCommand::line_to(20.0, 4.0),
        IconCommand::line_to(12.0, 20.0),
        IconCommand::Close,
    ])]);
    app.host_mut()
        .set_icons(IconRegistry::new().with("app-mark", mark.clone()));
    let mut root = app.root();
    let snapshot = root.snapshot().expect("snapshot");
    let icon_id = |name: &str| {
        snapshot
            .elements()
            .find(|element| {
                element.tag() == "icon"
                    && (element
                        .attr("name")
                        .and_then(SnapshotAttr::as_text)
                        .is_some_and(|value| value == name)
                        || element
                            .attr("glyph")
                            .and_then(SnapshotAttr::as_icon)
                            .and_then(|g| g.name())
                            .is_some_and(|value| value == name))
            })
            .map(SnapshotElement::id)
            .unwrap_or_else(|| panic!("no icon named {name}"))
    };
    {
        let scene = root.scene().expect("scene");
        assert_eq!(
            scene
                .node(icon_id("app-mark"))
                .expect("registered icon")
                .icon()
                .expect("placement")
                .glyph(),
            &ResolvedIconGlyph::from(mark)
        );
        assert_eq!(
            scene
                .node(icon_id("check"))
                .expect("builtin icon")
                .icon()
                .expect("placement")
                .glyph(),
            &ResolvedIconGlyph::Static(zenui::icons::CHECK)
        );
    }
    let tree = root.a11y().expect("accessibility tree");
    let labelled = tree.find_name("Favourite").expect("labelled icon");
    assert_eq!(labelled.control_type(), ControlType::Image);
    assert_eq!(
        tree.iter().filter(|node| node.tag() == "icon").count(),
        1,
        "only the labelled icon survives as an accessible node"
    );
}

fn image_window(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex-row gap-2">
            <image name="logo" class="w-8 h-8" alt="Company logo" />
            <image name="logo" class="w-8 h-8" />
        </view>
    }
}

#[test]
fn images_resolve_through_the_macro_and_the_test_host_registry() {
    let mut app = TestApp::new();
    app.mount_headless(|| image_window(None)).expect("mount");
    let logo = ImageAsset::from_pixels(
        ImageInfo::new(4, 2)
            .expect("valid dimensions")
            .with_alpha(ImageAlphaMode::Straight),
        [255u8, 0, 0, 255].repeat(8),
    )
    .expect("valid pixels");
    app.host_mut()
        .set_images(ImageRegistry::new().with("logo", logo.clone()));
    let mut root = app.root();
    let snapshot = root.snapshot().expect("snapshot");
    let images = snapshot
        .elements()
        .filter(|element| element.tag() == "image")
        .map(SnapshotElement::id)
        .collect::<Vec<_>>();
    assert_eq!(images.len(), 2);
    {
        let scene = root.scene().expect("scene");
        for id in &images {
            let element = scene.node(*id).expect("image element");
            assert_eq!(
                element.image().expect("placement").handle(),
                Some(logo.handle())
            );
            assert_eq!(
                (element.rect().width, element.rect().height),
                (32.0, 32.0),
                "w-8 h-8 sizes the content box"
            );
        }
    }
    let tree = root.a11y().expect("accessibility tree");
    let named = tree.find_name("Company logo").expect("alt name");
    assert_eq!(named.control_type(), ControlType::Image);
    assert_eq!(
        tree.iter().filter(|node| node.tag() == "image").count(),
        1,
        "an image without alt, label or action is decorative"
    );
}

fn role_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view role="main" aria:label="Roles">
            <view role="dialog" aria:label="Dialog" />
            <view role="tree" aria:label="Tree">
                <view role="treeitem" aria:label="Tree item" />
            </view>
            <view role="tablist" aria:label="Tabs">
                <view role="tab" aria:label="Tab one" />
            </view>
            <view role="table" aria:label="Table">
                <view role="row" aria:label="Row one">
                    <view role="cell" aria:label="Cell one" />
                </view>
            </view>
            <view role="menu" aria:label="Menu">
                <view role="menuitem" aria:label="Menu item" />
            </view>
            <view role="progressbar" aria:label="Progress" />
            <view role="slider" aria:label="Volume" />
            <view role="separator" aria:label="Separator" />
            <view role="status" aria:label="Status" />
            <view role="alert" aria:label="Alert" />
            <view role="image" aria:label="Logo" />
            <view role="link" aria:label="Docs" />
            <view role="combobox" aria:label="Combo" />
            <view role="radio" aria:label="Radio" />
            <view role="switch" aria:label="Switch" />
            <view role="tooltip" aria:label="Tip" />
            <view role="scrollview" aria:label="Scroller" />
        </view>
    }
}

#[test]
fn the_accessibility_tree_maps_typed_roles_to_control_types() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), role_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let tree = win.a11y().expect("accessibility tree");
    for (name, expected) in [
        ("Roles", ControlType::Group),
        ("Dialog", ControlType::Pane),
        ("Tree", ControlType::Tree),
        ("Tree item", ControlType::TreeItem),
        ("Tabs", ControlType::Tab),
        ("Tab one", ControlType::TabItem),
        ("Table", ControlType::Table),
        ("Row one", ControlType::DataItem),
        ("Cell one", ControlType::DataItem),
        ("Menu", ControlType::Menu),
        ("Menu item", ControlType::MenuItem),
        ("Progress", ControlType::ProgressBar),
        ("Volume", ControlType::Slider),
        ("Separator", ControlType::Separator),
        ("Status", ControlType::StatusBar),
        ("Alert", ControlType::Pane),
        ("Logo", ControlType::Image),
        ("Docs", ControlType::Hyperlink),
        ("Combo", ControlType::ComboBox),
        ("Radio", ControlType::RadioButton),
        ("Switch", ControlType::Button),
        ("Tip", ControlType::ToolTip),
        ("Scroller", ControlType::Pane),
    ] {
        assert_eq!(
            tree.find_name(name).map(|node| node.control_type()),
            Some(expected),
            "{name}"
        );
    }
}

#[test]
fn scrolling_moves_the_windowed_for_row_band() {
    let mut runtime = Runtime::with_clock(FakeClock::new());
    open_todo_window(&mut runtime).expect("open the todo window");
    for index in 0..100 {
        runtime
            .input("What needs to be done?", &format!("Task {index}"))
            .expect("draft");
        runtime.submit("Add task").expect("add");
    }
    let window = runtime
        .windows()
        .into_iter()
        .find(|info| info.window.key() == "main")
        .expect("main window")
        .window;
    let mut app = TestApp::with_runtime(runtime);
    let mut win = app.window(window).expect("view");

    let before = win.scene_summary().expect("first scene");
    let band = before.bands.first().expect("the todo list is windowed");
    assert_eq!(band.first_row, 0);
    assert!(band.total_rows >= 100);
    let mounted_before = before.nodes.len();

    win.scroll_to(600).expect("scroll");
    let after = win.scene_summary().expect("second scene");
    let band = after.bands.first().expect("band after scrolling");
    assert!(after.scroll > 0);
    assert!(band.first_row > 0, "the mounted window moved down");
    assert!(
        after.nodes.len() <= mounted_before,
        "scrolling does not mount more than the visible window"
    );
}

fn overlay_window(_: WindowCtx) -> MountResult<MountPlan> {
    let trigger = element_ref();
    view! {
        <view>
            <button ref={trigger} aria:label="Trigger">"Open"</button>
            <overlay
                anchor={trigger}
                side="right"
                align="center"
                offset="6"
                open={true}
                anchor-facts="none"
            >
                <view aria:label="Popup">"Popup"</view>
            </overlay>
        </view>
    }
}

#[test]
fn an_overlay_intrinsic_publishes_its_attributes_and_placement() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), overlay_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let snapshot = win.snapshot().expect("snapshot");
    let overlay = snapshot
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the overlay element");
    assert_eq!(
        overlay.attr("side").and_then(SnapshotAttr::as_text),
        Some("right")
    );
    assert_eq!(
        overlay.attr("align").and_then(SnapshotAttr::as_text),
        Some("center")
    );
    assert_eq!(
        overlay.attr("offset").and_then(SnapshotAttr::as_text),
        Some("6")
    );
    assert_eq!(
        overlay.attr("open").and_then(SnapshotAttr::as_bool),
        Some(true)
    );
    let anchor = overlay
        .semantics()
        .relations()
        .and_then(|relations| relations.anchor())
        .expect("the anchor relation resolves to a committed node");
    assert!(
        snapshot.elements().any(|element| element.id() == anchor),
        "the anchor is a committed element"
    );

    let overlay_id = overlay.id();
    let scene = win.scene().expect("scene");
    let placement = scene.placement(overlay_id).expect("resolved placement");
    assert_eq!(placement.side(), PlacementSide::Right);
    assert_eq!(placement.align(), PlacementAlign::Center);
    assert_eq!(
        placement.anchor_rect(),
        scene.node(anchor).map(|node| node.rect())
    );
    assert!(
        scene
            .node(overlay_id)
            .expect("overlay geometry")
            .placement()
            .is_some(),
        "the overlay root reports its resolved placement"
    );

    let tree = win.a11y().expect("accessibility");
    assert_eq!(
        tree.find_name("Popup").map(|node| node.control_type()),
        Some(ControlType::Group),
        "overlay content keeps its logical parentage and UIA bounds"
    );
}

fn tooltip_window(_: WindowCtx) -> MountResult<MountPlan> {
    let anchor = element_ref();
    let tip = element_ref();
    let open = signal(false);
    view! {
        <view>
            <button
                ref={anchor}
                aria:label="Save"
                described-by={tip}
                on:click={move || open.set(!open.get())}
            >"Save"</button>
            <overlay
                ref={tip}
                anchor={anchor}
                open={open}
                role="tooltip"
                aria:label="Saves the file"
                side="bottom"
                align="center"
                offset="6"
                anchor-facts="none"
            >
                <text>"Saves the file"</text>
            </overlay>
        </view>
    }
}

#[test]
fn tooltip_content_and_geometry_are_published_only_while_open() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), tooltip_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");

    let overlay_id = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "overlay")
        .expect("the tooltip overlay")
        .id();

    {
        let tree = win.a11y().expect("accessibility");
        assert!(
            tree.find_name("Saves the file").is_none(),
            "closed tooltip content is not published"
        );
        assert_eq!(
            tree.find_name("Save").and_then(|node| node.help_text()),
            None,
            "a closed overlay subtree supplies no description text"
        );
    }
    assert!(
        win.scene().expect("scene").placement(overlay_id).is_none(),
        "the closed overlay has no committed geometry"
    );

    win.click("Save").expect("open the tooltip");
    {
        let tree = win.a11y().expect("accessibility");
        assert_eq!(
            tree.find_name("Saves the file")
                .map(|node| node.control_type()),
            Some(ControlType::ToolTip)
        );
        assert_eq!(
            tree.find_name("Save").and_then(|node| node.help_text()),
            Some("Saves the file"),
            "described-by projects the open tooltip as HelpText"
        );
    }
    let scene = win.scene().expect("scene");
    let placement = scene
        .placement(overlay_id)
        .expect("the open overlay is placed");
    assert_eq!(placement.side(), PlacementSide::Bottom);
    let arrow = scene
        .overlay_arrow(overlay_id, 8.0)
        .expect("the anchored tooltip has an arrow");
    let rect = scene.node(overlay_id).expect("geometry").rect();
    assert_eq!(arrow.center().y, rect.y, "the arrow faces the anchor above");
    assert!(arrow.center().x >= rect.x && arrow.center().x <= rect.right());

    win.click("Save").expect("close the tooltip");
    {
        let tree = win.a11y().expect("accessibility");
        assert!(
            tree.find_name("Saves the file").is_none(),
            "closing removes the tooltip from the publication"
        );
        assert_eq!(
            tree.find_name("Save").and_then(|node| node.help_text()),
            None,
            "HelpText disappears with the closed description target"
        );
    }
    assert!(
        win.scene().expect("scene").placement(overlay_id).is_none(),
        "the closed overlay is no longer placed"
    );
}

fn cursor_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input aria:label="editor" />
            <button aria:label="disabled" disabled={true}>"Disabled"</button>
            <view
                aria:label="handle"
                class="cursor-grab"
                style:height={once(px(40.0))}
            />
            <view
                aria:label="split"
                role="separator"
                orientation="vertical"
                style:height={once(px(8.0))}
            />
        </view>
    }
}

#[test]
fn the_headless_scene_projects_cursor_semantics() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), cursor_window)?;
        Ok(())
    })
    .expect("catalog");
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let snapshot = win.snapshot().expect("snapshot");
    let scene = win.scene().expect("scene");
    let id = |label| snapshot.find_label(label).expect("label").id();
    let center = |node| {
        let rect = scene.node(node).expect("element").rect();
        Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
    };
    assert_eq!(
        scene.cursor_at(center(id("editor")), false),
        Cursor::Text,
        "editors use the text cursor"
    );
    assert_eq!(
        scene.cursor_at(center(id("disabled")), false),
        Cursor::NotAllowed,
        "disabled controls reject the pointer"
    );
    assert_eq!(scene.cursor_at(center(id("handle")), false), Cursor::Grab);
    assert_eq!(
        scene.cursor_at(center(id("handle")), true),
        Cursor::Grabbing,
        "the pressed projection does not mutate the scene"
    );
    assert_eq!(
        scene.cursor_at(center(id("split")), false),
        Cursor::ResizeHorizontal,
        "a vertical separator resizes columns"
    );
}

fn component_image_window(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    let source = signal(String::new());
    let load = source;
    view! {
        <view class="flex-row gap-2">
            <Image
                source={ImageSource::name(source)}
                alt="Company logo"
                options={ImageOptions::default()
                    .width(px(48.0))
                    .height(px(32.0))}
            />
            <button aria:label="load" on:click={move || load.set(String::from("logo"))}>"load"</button>
        </view>
    }
}

#[test]
fn the_image_component_swaps_from_placeholder_to_registered_pixels_in_place() {
    let mut app = TestApp::new();
    app.declare_windows(|catalog| {
        catalog.window(WindowSpec::new("main").primary(), |_| {
            component_image_window(None)
        })?;
        Ok(())
    })
    .expect("catalog");
    let logo = ImageAsset::from_pixels(
        ImageInfo::new(4, 2)
            .expect("valid dimensions")
            .with_alpha(ImageAlphaMode::Straight),
        [255u8, 0, 0, 255].repeat(8),
    )
    .expect("valid pixels");
    app.host_mut()
        .set_images(ImageRegistry::new().with("logo", logo.clone()));
    let window = app.show("main").expect("show");
    let mut win = app.window(window).expect("view");
    let id = win
        .snapshot()
        .expect("snapshot")
        .elements()
        .find(|element| element.tag() == "image")
        .map(SnapshotElement::id)
        .expect("image leaf");
    {
        let scene = win.scene().expect("scene");
        let element = scene.node(id).expect("image element");
        assert!(element.image().expect("placement").is_placeholder());
        assert_eq!((element.rect().width, element.rect().height), (48.0, 32.0));
    }
    let tree = win.a11y().expect("accessibility tree");
    assert_eq!(
        tree.find_name("Company logo")
            .expect("alt name while loading")
            .control_type(),
        ControlType::Image
    );

    win.click("load").expect("load the image");
    let scene = win.scene().expect("scene");
    let element = scene.node(id).expect("image element");
    let placed = element.image().expect("placement");
    assert!(!placed.is_placeholder());
    assert_eq!(placed.handle(), Some(logo.handle()));
    assert_eq!(
        (element.rect().width, element.rect().height),
        (48.0, 32.0),
        "the declared box survives the swap"
    );
}
