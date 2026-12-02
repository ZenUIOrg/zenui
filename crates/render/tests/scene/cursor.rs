//! 光标语义：命中路径、角色默认、禁用/只读与抓取瞬态的投影。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::Direction;
use zenui_render::{Cursor, InteractionPaths, Point, Scene, SceneEnv, Viewport};

fn window<F>(key: &'static str, factory: F) -> (Runtime, WindowCtx)
where
    F: Fn(WindowCtx) -> MountResult<MountPlan> + 'static,
{
    let mut app = Runtime::new();
    let window = app.open_window(key, factory).expect("open the window");
    (app, window)
}

fn viewport() -> Viewport {
    Viewport::new(400.0, 400.0, 1.0).expect("viewport")
}

fn scene(app: &Runtime, window: WindowCtx, direction: Direction) -> Scene {
    let snapshot = app.presentation_of(window).expect("snapshot");
    Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default().with_direction(direction),
        &InteractionPaths::default(),
    )
    .expect("scene")
}

fn node(app: &Runtime, window: WindowCtx, label: &str) -> NodeId {
    app.presentation_of(window)
        .expect("snapshot")
        .find_label(label)
        .unwrap_or_else(|| panic!("labelled element `{label}`"))
        .id()
}

fn center(scene: &Scene, node: NodeId) -> Point {
    let rect = scene.node(node).expect("scene element").rect();
    Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)
}

fn cursor(app: &Runtime, window: WindowCtx, label: &str) -> Cursor {
    let scene = scene(app, window, Direction::Ltr);
    let node = node(app, window, label);
    scene.node(node).expect("scene element").cursor()
}

fn default_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <text-input aria:label="editor" />
            <button aria:label="button">"Button"</button>
            <checkbox aria:label="check" />
            <view aria:label="plain" style:height={once(px(40.0))} />
            <view
                aria:label="row-split"
                role="separator"
                style:height={once(px(8.0))}
            />
            <view
                aria:label="col-split"
                role="separator"
                orientation="vertical"
                style:width={once(px(8.0))}
                style:height={once(px(40.0))}
            />
        </view>
    }
}

#[test]
fn intrinsic_and_role_defaults_resolve_to_the_documented_cursors() {
    let (app, window) = window("main", default_window);
    let scene = scene(&app, window, Direction::Ltr);
    let at = |label| {
        let node = node(&app, window, label);
        scene.cursor_at(center(&scene, node), false)
    };
    assert_eq!(at("editor"), Cursor::Text, "editors use the text cursor");
    assert_eq!(at("button"), Cursor::Pointer);
    assert_eq!(at("check"), Cursor::Pointer);
    assert_eq!(at("plain"), Cursor::Default);
    assert_eq!(
        at("row-split"),
        Cursor::ResizeVertical,
        "a horizontal separator resizes rows"
    );
    assert_eq!(
        at("col-split"),
        Cursor::ResizeHorizontal,
        "a vertical separator resizes columns"
    );
    assert_eq!(
        scene.cursor_at(Point::new(-10.0, -10.0), false),
        Cursor::Default,
        "points outside the viewport have no element cursor"
    );
}

fn nested_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view aria:label="outer" class="cursor-pointer">
            <view aria:label="inherits" style:height={once(px(40.0))} />
            <view aria:label="opted-out" class="cursor-default" style:height={once(px(40.0))} />
            <view aria:label="textual" class="cursor-text" style:height={once(px(40.0))} />
        </view>
    }
}

#[test]
fn hit_path_transfer_uses_declared_values_and_inherits_through_nested_views() {
    let (app, window) = window("main", nested_window);
    assert_eq!(cursor(&app, window, "outer"), Cursor::Pointer);
    assert_eq!(
        cursor(&app, window, "inherits"),
        Cursor::Pointer,
        "a nested view inherits the nearest resolved cursor"
    );
    assert_eq!(
        cursor(&app, window, "opted-out"),
        Cursor::Default,
        "an explicit cursor-default stops inheritance"
    );
    assert_eq!(cursor(&app, window, "textual"), Cursor::Text);

    let scene = scene(&app, window, Direction::Ltr);
    let inherits = node(&app, window, "inherits");
    let textual = node(&app, window, "textual");
    let point = center(&scene, inherits);
    assert_eq!(scene.cursor_at(point, false), Cursor::Pointer);
    let point = center(&scene, textual);
    assert_eq!(scene.cursor_at(point, false), Cursor::Text);
}

fn disabled_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <button aria:label="disabled-button" disabled={true}>"Disabled"</button>
            <text-input aria:label="disabled-editor" disabled={true} />
            <text-input aria:label="readonly-editor" read-only={true} />
            <view aria:label="disabled-group" disabled={true}>
                <view aria:label="group-child" style:height={once(px(20.0))} />
                <button aria:label="group-button">"Group"</button>
            </view>
            <view aria:label="disabled-plain" class="cursor-pointer" disabled={true} />
        </view>
    }
}

#[test]
fn disabled_controls_and_their_subtrees_show_not_allowed() {
    let (app, window) = window("main", disabled_window);
    assert_eq!(cursor(&app, window, "disabled-button"), Cursor::NotAllowed);
    assert_eq!(cursor(&app, window, "disabled-editor"), Cursor::NotAllowed);
    assert_eq!(
        cursor(&app, window, "readonly-editor"),
        Cursor::Text,
        "read-only editing still selects text"
    );
    assert_eq!(
        cursor(&app, window, "group-button"),
        Cursor::NotAllowed,
        "an ancestor disabled state disables the control subtree"
    );
    assert_eq!(
        cursor(&app, window, "group-child"),
        Cursor::Default,
        "a non-control child does not become not-allowed by itself"
    );
    assert_eq!(
        cursor(&app, window, "disabled-plain"),
        Cursor::Pointer,
        "a disabled non-control keeps its declared cursor"
    );
}

fn grab_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view>
            <view
                aria:label="handle"
                class="cursor-grab"
                style:height={once(px(80.0))}
            />
            <button aria:label="target">"Target"</button>
        </view>
    }
}

#[test]
fn grab_projects_to_grabbing_only_while_the_pointer_is_down() {
    let (app, window) = window("main", grab_window);
    let scene = scene(&app, window, Direction::Ltr);
    let handle = node(&app, window, "handle");
    let target = node(&app, window, "target");
    let handle_point = center(&scene, handle);
    let target_point = center(&scene, target);

    assert_eq!(scene.cursor_at(handle_point, false), Cursor::Grab);
    assert_eq!(scene.cursor_at(handle_point, true), Cursor::Grabbing);
    assert_eq!(
        scene.cursor_for(handle, true),
        Some(Cursor::Grabbing),
        "capture resolves the captured node directly"
    );
    assert_eq!(scene.cursor_at(target_point, true), Cursor::Pointer);
}

fn direction_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <view class="flex-row">
            <view
                aria:label="col-split"
                role="separator"
                orientation="vertical"
                style:width={once(px(8.0))}
                style:height={once(px(80.0))}
            />
            <view
                aria:label="handle"
                class="cursor-grab"
                style:width={once(px(80.0))}
                style:height={once(px(80.0))}
            />
            <text-input aria:label="editor" style:width={once(px(80.0))} />
        </view>
    }
}

#[test]
fn cursor_resolution_is_invariant_under_rtl_layout() {
    let (app, window) = window("main", direction_window);
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = scene(&app, window, direction);
        assert_eq!(scene.direction(), direction);
        assert_eq!(
            scene
                .node(node(&app, window, "col-split"))
                .expect("splitter")
                .cursor(),
            Cursor::ResizeHorizontal,
            "{direction:?}"
        );
        assert_eq!(
            scene
                .node(node(&app, window, "handle"))
                .expect("handle")
                .cursor(),
            Cursor::Grab,
            "{direction:?}"
        );
        assert_eq!(
            scene
                .node(node(&app, window, "editor"))
                .expect("editor")
                .cursor(),
            Cursor::Text,
            "{direction:?}"
        );
    }
}

fn overflowing_window(_: WindowCtx) -> MountResult<MountPlan> {
    view! {
        <button aria:label="tall" style:height={once(px(600.0))}>"Tall"</button>
    }
}

#[test]
fn the_overlay_scrollbar_has_no_element_cursor() {
    let (app, window) = window("main", overflowing_window);
    let snapshot = app.presentation_of(window).expect("snapshot");
    let scene = Scene::build_with(
        &snapshot,
        Viewport::new(200.0, 120.0, 1.0).expect("viewport"),
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("scene");
    let bar = scene
        .scrollbar()
        .expect("a scrollable viewport has a scrollbar");
    let thumb = bar.thumb();
    let point = Point::new(thumb.x + thumb.width / 2.0, thumb.y + thumb.height / 2.0);
    assert!(bar.hit(point));
    assert_eq!(scene.cursor_at(point, false), Cursor::Default);
}
