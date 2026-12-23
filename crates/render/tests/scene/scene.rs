#![allow(dead_code, unused_braces)]

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, SpacingToken, TokenId, TokenValue};
use zenui_demo::*;
use zenui_render::{
    DecorationKind, InteractionPaths, Point, Rect, Scene, SceneCache, SceneElement, SceneEnv,
    SceneError, Viewport,
};

/// 浅色主题解析一个颜色 token；class 颜色在场景构建时已展开成具体字节。
fn token_color(token: ColorToken) -> Color {
    Color::Literal(
        Theme::light()
            .color(token)
            .expect("the built-in theme covers every token"),
    )
}

/// 深色主题解析一个颜色 token。
fn dark_token_color(token: ColorToken) -> Color {
    Color::Literal(
        Theme::dark()
            .color(token)
            .expect("the built-in theme covers every token"),
    )
}

fn runtime() -> Runtime {
    let mut app = Runtime::new();
    open_todo_window(&mut app).expect("open window");
    app
}

fn add(app: &mut Runtime, title: &str) {
    app.input("What needs to be done?", title).expect("input");
    app.submit("Add task").expect("submit");
}

fn viewport(width: f32) -> Viewport {
    Viewport::new(width, 600.0, 1.0).expect("viewport")
}

fn build_scene(snapshot: &PresentationSnapshot, width: f32) -> Scene {
    Scene::build(snapshot, viewport(width)).expect("scene")
}

fn build_scaled(snapshot: &PresentationSnapshot, width: f32, percent: u16) -> Scene {
    Scene::build_with(
        snapshot,
        viewport(width),
        &SceneEnv::default().with_text_scale_percent(percent),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scaled scene")
}

fn by_text(snapshot: &PresentationSnapshot, tag: &str, text: &str) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.tag() == tag && element.text() == text)
        .map(SnapshotElement::id)
        .unwrap_or_else(|| panic!("no {tag} with text {text:?}"))
}

fn background_by_label(
    snapshot: &PresentationSnapshot,
    scene: &Scene,
    label: &str,
) -> Option<Color> {
    scene
        .node(snapshot.find_label(label).expect("labelled element").id())
        .expect("scene element")
        .resolved_style()
        .background()
}

fn background_by_text(snapshot: &PresentationSnapshot, scene: &Scene, text: &str) -> Option<Color> {
    scene
        .node(by_text(snapshot, "button", text))
        .expect("button")
        .resolved_style()
        .background()
}

#[test]
fn long_toolbar_labels_stay_inside_their_buttons() {
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);

    for label in ["Load sample", "Import file"] {
        let element = scene
            .node(by_text(&snapshot, "button", label))
            .expect("toolbar button");
        let glyphs: Vec<_> = element.text().iter().flat_map(|run| run.glyphs()).collect();
        let baseline = glyphs.first().expect("a label glyph").y;
        assert!(
            glyphs.iter().all(|glyph| (glyph.y - baseline).abs() < 0.01),
            "{label:?} wraps onto a second line"
        );
        let rect = element.rect();
        assert!(
            baseline < rect.y + rect.height,
            "{label:?} sits inside its button"
        );
    }
}

#[test]
fn a_narrow_toolbar_wraps_instead_of_clipping() {
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let width = 420.0;
    let scene = build_scene(&snapshot, width);

    let mut rows = std::collections::BTreeSet::new();
    for label in [
        "Reverse",
        "Clear done",
        "Load sample",
        "Import file",
        "Theme",
        "Details",
    ] {
        let rect = scene
            .node(by_text(&snapshot, "button", label))
            .expect("toolbar button")
            .rect();
        assert!(
            rect.x >= 0.0 && rect.right() <= width + 0.5,
            "{label} is clipped at {width}: {rect:?}"
        );
        rows.insert(rect.y.round() as i32);
    }
    assert!(
        rows.len() > 1,
        "the toolbar wraps onto multiple rows, saw {rows:?}"
    );
}

#[test]
fn a_long_value_stays_inside_its_input() {
    let mut app = runtime();
    let value = "word ".repeat(40);
    app.input("What needs to be done?", &value).expect("input");
    app.focus("What needs to be done?").expect("focus");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 220.0);
    let node = snapshot
        .find_label("What needs to be done?")
        .expect("draft input");
    let input = scene.node(node.id()).expect("scene input");
    let rect = input.rect();
    let glyphs: Vec<_> = input.text().iter().flat_map(|run| run.glyphs()).collect();
    assert!(!glyphs.is_empty(), "the value is laid out");
    assert!(
        glyphs.iter().all(|glyph| glyph.y <= rect.y + rect.height),
        "every line stays inside the input"
    );
    let caret = scene.caret(node.id()).expect("caret");
    assert!(
        caret.y + caret.height <= rect.y + rect.height + 0.5,
        "the caret stays inside the input: {caret:?} vs {rect:?}"
    );
}

#[test]
fn the_todo_snapshot_lays_out_non_zero_ordered_boxes() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);

    let expected: Vec<NodeId> = snapshot.elements().map(SnapshotElement::id).collect();
    let actual: Vec<NodeId> = scene.elements().iter().map(SceneElement::id).collect();
    assert_eq!(
        actual, expected,
        "without z-index the scene keeps committed pre-order"
    );

    // 窗口化 For 的 spacer 在窗口恰好覆盖全部行时高度为零，这是声明范围的一部分。
    let spacers: Vec<NodeId> = snapshot
        .elements()
        .filter(|element| element.semantics().role() == Some(Role::Spacer))
        .map(SnapshotElement::id)
        .collect();
    assert_eq!(spacers.len(), 2, "the windowed list has two spacers");

    for element in scene.elements() {
        if spacers.contains(&element.id()) {
            continue;
        }
        let rect = element.rect();
        assert!(
            rect.width > 0.0 && rect.height > 0.0,
            "{} {:?} has zero geometry: {rect:?}",
            element.tag(),
            element.id()
        );
    }

    let root = scene.elements().first().expect("root view");
    assert_eq!(root.tag(), "view");
    assert_eq!(root.rect().width, 800.0, "the root fills the viewport");

    let all = scene
        .node(by_text(&snapshot, "button", "All"))
        .expect("All button");
    let active = scene
        .node(by_text(&snapshot, "button", "Active"))
        .expect("Active button");
    let done = scene
        .node(by_text(&snapshot, "button", "Done"))
        .expect("Done button");
    assert!(
        all.rect().x < active.rect().x && active.rect().x < done.rect().x,
        "filter buttons are ordered left to right"
    );
    assert!((all.rect().y - active.rect().y).abs() < 0.01);

    let checkbox = scene
        .node(
            snapshot
                .find_label("Complete Write tests")
                .expect("checkbox")
                .id(),
        )
        .expect("scene checkbox");
    let editor = scene
        .node(
            snapshot
                .find_label("Edit Write tests")
                .expect("editor")
                .id(),
        )
        .expect("scene editor");
    let delete = scene
        .node(
            snapshot
                .find_label("Delete Write tests")
                .expect("delete")
                .id(),
        )
        .expect("scene delete");
    assert!(
        checkbox.rect().x < editor.rect().x && editor.rect().x < delete.rect().x,
        "row controls are ordered left to right"
    );
    assert!(checkbox.rect().width <= 16.0, "the checkbox keeps its box");
    assert!(editor.rect().width > editor.rect().height);
}

#[test]
fn the_save_and_folder_actions_stay_inside_every_supported_viewport() {
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let viewports = [
        Viewport::new(900.0, 700.0, 1.0).expect("the default viewport"),
        Viewport::new(900.0, 700.0, 1.5).expect("the acceptance-scale viewport"),
        Viewport::new(800.0, 600.0, 1.0).expect("the scene test viewport"),
    ];

    for viewport in viewports {
        let scene = Scene::build(&snapshot, viewport).expect("scene");
        for label in ["Save tasks", "Choose folder"] {
            let element = scene
                .node(by_text(&snapshot, "button", label))
                .expect("toolbar action");
            let rect = element.rect();
            assert!(
                rect.x >= 0.0 && rect.x + rect.width <= viewport.width(),
                "{label:?} stays horizontally inside {viewport:?}: {rect:?}"
            );
            assert!(
                rect.y >= 0.0 && rect.y + rect.height <= viewport.height(),
                "{label:?} stays vertically inside {viewport:?}: {rect:?}"
            );
        }
    }
}

#[test]
fn text_shaping_produces_latin_and_cjk_glyph_runs() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    add(&mut app, "中文任务");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);

    for text in ["Write tests", "中文任务"] {
        let id = by_text(&snapshot, "text", text);
        let runs = scene.node(id).expect("scene text").text();
        assert!(!runs.is_empty(), "{text:?} produces a run");
        let glyphs: Vec<_> = runs.iter().flat_map(|run| run.glyphs()).collect();
        assert!(!glyphs.is_empty(), "{text:?} produces glyphs");
        assert!(
            glyphs
                .iter()
                .all(|glyph| glyph.x.is_finite() && glyph.y.is_finite()),
            "{text:?} has finite glyph positions"
        );
        assert!(
            runs.iter().all(|run| run.font_size() > 0.0),
            "{text:?} has a resolved font size"
        );
    }
}

#[test]
fn hit_testing_returns_the_topmost_control() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);

    let targets = [
        by_text(&snapshot, "button", "All"),
        snapshot
            .find_label("Complete Write tests")
            .expect("checkbox")
            .id(),
        snapshot
            .find_label("Edit Write tests")
            .expect("editor")
            .id(),
    ];
    for id in targets {
        let element = scene.node(id).expect("scene element");
        let rect = element.rect();
        let center = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        assert_eq!(
            scene.hit_test(center),
            Some(id),
            "topmost hit for {}",
            element.tag()
        );
    }
    assert_eq!(scene.hit_test(Point::new(-1.0, -1.0)), None);
    assert_eq!(scene.hit_test(Point::new(10_000.0, 10_000.0)), None);
}

#[test]
fn caret_and_selection_geometry_follow_local_edit_state() {
    let mut app = runtime();
    add(&mut app, "Alpha");
    app.input("Edit Alpha", "Alpha").expect("seed the editor");

    let idle = app.presentation().expect("snapshot");
    let idle_id = idle.find_label("Edit Alpha").expect("editor").id();
    assert!(
        build_scene(&idle, 800.0).caret(idle_id).is_none(),
        "an unfocused input draws no caret"
    );

    app.focus("Edit Alpha").expect("focus");
    assert!(app.set_caret("Edit Alpha", 1), "place the caret");

    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let id = snapshot.find_label("Edit Alpha").expect("editor").id();
    let input = scene.node(id).expect("scene editor").rect();
    let first = scene.caret(id).expect("caret geometry");
    assert!(
        first.x >= input.x && first.right() <= input.right() + 0.01,
        "the caret stays inside the input"
    );
    assert!(first.height > 0.0);
    assert!(
        scene
            .decorations()
            .iter()
            .all(|decoration| decoration.node() != id
                || decoration.kind() != DecorationKind::Selection),
        "a collapsed selection paints no highlight"
    );

    assert!(app.set_caret("Edit Alpha", 4), "move the caret");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let later = scene.caret(id).expect("caret geometry");
    assert!(later.x > first.x, "the caret follows the character offset");

    app.compose_start("Edit Alpha").expect("start composing");
    app.compose_update("Edit Alpha", "ni")
        .expect("update preedit");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let composing = scene.caret(id).expect("caret during composition");
    assert!(composing.x > later.x, "the caret follows the preedit end");
    let underlines: Vec<_> = scene
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == id && decoration.kind() == DecorationKind::PreeditUnderline
        })
        .collect();
    assert!(!underlines.is_empty(), "preedit is decorated");
    assert!(
        underlines
            .iter()
            .all(|decoration| decoration.rect().width > 0.0 && decoration.rect().height > 0.0)
    );
    assert!(
        scene
            .node(id)
            .expect("scene editor")
            .text()
            .iter()
            .any(|run| !run.glyphs().is_empty()),
        "the preedit text is shaped"
    );

    app.compose_cancel("Edit Alpha").expect("cancel composing");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    assert!(
        scene
            .decorations()
            .iter()
            .all(|decoration| decoration.kind() != DecorationKind::PreeditUnderline),
        "cancel removes the preedit decoration"
    );
}

fn seeded_editor() -> (Runtime, NodeId) {
    let mut app = runtime();
    add(&mut app, "Alpha");
    app.input("Edit Alpha", "Alpha").expect("seed the editor");
    app.focus("Edit Alpha").expect("focus");
    let id = app
        .presentation()
        .expect("snapshot")
        .find_label("Edit Alpha")
        .expect("editor")
        .id();
    (app, id)
}

#[test]
fn caret_clicks_snap_to_the_nearest_character_boundary() {
    let (mut app, id) = seeded_editor();
    for offset in [0, 3, 5] {
        assert!(app.set_caret("Edit Alpha", offset), "place caret {offset}");
        let snapshot = app.presentation().expect("snapshot");
        let scene = build_scene(&snapshot, 800.0);
        let caret = scene.caret(id).expect("caret geometry");
        let point = Point::new(caret.x, caret.y + caret.height / 2.0);
        assert_eq!(
            scene.node(id).expect("editor").caret_index(point),
            Some(offset),
            "clicking the caret {offset} boundary selects offset {offset}"
        );
    }
}

#[test]
fn caret_clicks_past_the_text_clamp_and_non_text_elements_have_no_index() {
    let (app, id) = seeded_editor();
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let editor = scene.node(id).expect("editor");
    let rect = editor.rect();
    assert_eq!(
        editor.caret_index(Point::new(rect.right() + 40.0, rect.y + rect.height / 2.0)),
        Some(5),
        "clicking past the end clamps to the last boundary"
    );

    let all = scene
        .node(by_text(&snapshot, "button", "All"))
        .expect("All button");
    assert_eq!(
        all.caret_index(Point::new(all.rect().x, all.rect().y)),
        None,
        "non-text elements have no caret index"
    );
}

#[test]
fn caret_clicks_map_a_longer_preedit_back_to_the_value() {
    let (mut app, id) = seeded_editor();
    app.set_selection_node(id, 1, 3)
        .expect("select for composition");
    app.compose_start("Edit Alpha").expect("start composing");
    app.compose_update("Edit Alpha", "XYZ")
        .expect("update preedit");

    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let editor = scene.node(id).expect("editor");
    let caret = scene.caret(id).expect("composition caret");
    let caret_point = Point::new(caret.x, caret.y + caret.height / 2.0);
    let glyphs: Vec<_> = editor.text().iter().flat_map(|run| run.glyphs()).collect();

    assert_eq!(
        editor.caret_index(caret_point),
        Some(3),
        "the preedit end maps to the end of the replaced range"
    );

    let preedit = glyphs.get(1).expect("the first preedit glyph");
    let inside = Point::new(
        preedit.x + preedit.advance / 2.0,
        caret.y + caret.height / 2.0,
    );
    assert_eq!(
        editor.caret_index(inside),
        Some(1),
        "a click inside the preedit clamps to the composition base"
    );

    let after = glyphs.get(4).expect("the glyph after the preedit");
    let shifted = Point::new(after.x + after.advance * 0.9, caret.y + caret.height / 2.0);
    assert_eq!(
        editor.caret_index(shifted),
        Some(4),
        "clicks after the preedit shift by the replaced range"
    );
}

#[test]
fn an_empty_preedit_click_clamps_to_the_composition_base() {
    let (mut app, id) = seeded_editor();
    app.set_selection_node(id, 1, 3)
        .expect("select for composition");
    app.compose_start("Edit Alpha").expect("start composing");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let editor = scene.node(id).expect("editor");
    let caret = scene.caret(id).expect("composition caret");
    let glyphs: Vec<_> = editor.text().iter().flat_map(|run| run.glyphs()).collect();
    let first_remaining = glyphs.get(1).expect("the first glyph after the base");
    let point = Point::new(first_remaining.x + 1.0, caret.y + caret.height / 2.0);
    assert_eq!(
        editor.caret_index(point),
        Some(1),
        "an empty preedit clamps to its insertion point"
    );
}

#[test]
fn a_viewport_resize_relayouts_while_node_ids_stay_stable() {
    let mut app = runtime();
    add(
        &mut app,
        "A rather long task title that needs more room when the window is narrow",
    );
    let snapshot = app.presentation().expect("snapshot");
    let narrow = build_scene(&snapshot, 420.0);
    let wide = build_scene(&snapshot, 900.0);

    let narrow_ids: Vec<NodeId> = narrow.elements().iter().map(SceneElement::id).collect();
    let wide_ids: Vec<NodeId> = wide.elements().iter().map(SceneElement::id).collect();
    assert_eq!(narrow_ids, wide_ids, "a resize keeps every Node ID");

    assert_eq!(narrow.elements()[0].rect().width, 420.0);
    assert_eq!(wide.elements()[0].rect().width, 900.0);

    let title = by_text(
        &snapshot,
        "text",
        "A rather long task title that needs more room when the window is narrow",
    );
    let narrow_title = narrow.node(title).expect("narrow title").rect();
    let wide_title = wide.node(title).expect("wide title").rect();
    assert!(
        narrow_title.width < wide_title.width,
        "narrow={narrow_title:?} wide={wide_title:?}"
    );

    let scaled = Scene::build(
        &snapshot,
        Viewport::new(900.0, 600.0, 2.0).expect("viewport"),
    )
    .expect("scene");
    assert_eq!(scaled.viewport().scale(), 2.0);
    assert_eq!(
        scaled.elements()[0].rect().width,
        900.0,
        "geometry stays in logical pixels"
    );

    let short = Scene::build(
        &snapshot,
        Viewport::new(900.0, 300.0, 1.0).expect("viewport"),
    )
    .expect("scene");
    let tall = Scene::build(
        &snapshot,
        Viewport::new(900.0, 900.0, 1.0).expect("viewport"),
    )
    .expect("scene");
    assert_eq!(short.content_extent().height, 300.0);
    assert_eq!(tall.content_extent().height, 900.0);
    assert_eq!(short.elements()[0].id(), tall.elements()[0].id());
}

#[test]
fn unsupported_tags_and_attributes_are_explicit_errors() {
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::element(
            "canvas",
            Vec::new(),
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let error = Scene::build(&snapshot, viewport(800.0)).expect_err("unsupported tag");
    match error {
        SceneError::UnsupportedTag { tag, .. } => assert_eq!(tag, "canvas"),
        other => panic!("expected UnsupportedTag, got {other:?}"),
    }

    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::element(
            "view",
            vec![zenui::view::attr("style:width", "12px")],
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let error = Scene::build(&snapshot, viewport(800.0)).expect_err("unsupported attribute");
    match error {
        SceneError::UnsupportedAttribute { name, .. } => assert_eq!(name, "style:width"),
        other => panic!("expected UnsupportedAttribute, got {other:?}"),
    }

    // `tab-index` 属于 runtime 的焦点顺序，不是场景输入；场景接受它且
    // 不读取其值。
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::element(
            "view",
            vec![zenui::view::attr("tab-index", "-1")],
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    Scene::build(&snapshot, viewport(800.0)).expect("tab-index is layout-neutral");

    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::element(
            "text-input",
            vec![zenui::view::attr("spellcheck", "true")],
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    match Scene::build(&snapshot, viewport(800.0)) {
        Err(SceneError::UnsupportedAttribute { name, .. }) => assert_eq!(name, "spellcheck"),
        other => panic!("expected UnsupportedAttribute for spellcheck, got {other:?}"),
    }

    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::element(
            "view",
            vec![zenui::view::attr("class", "px-2")],
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    match Scene::build(&snapshot, viewport(800.0)) {
        Err(SceneError::UnsupportedAttribute { name, .. }) => assert_eq!(name, "class"),
        other => panic!("expected UnsupportedAttribute for class, got {other:?}"),
    }

    // `tab-index` 属于 runtime 的焦点顺序，不是场景输入；场景接受它且
    // 不读取其值。
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::element(
            "view",
            vec![zenui::view::attr("tab-index", "-1")],
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    Scene::build(&snapshot, viewport(800.0)).expect("tab-index is layout-neutral");

    assert!(matches!(
        Viewport::new(f32::NAN, 600.0, 1.0),
        Err(SceneError::InvalidViewport { .. })
    ));
    assert!(matches!(
        Viewport::new(800.0, 600.0, 0.0),
        Err(SceneError::InvalidViewport { .. })
    ));
}

#[test]
fn leaf_intrinsics_and_bare_root_text_are_explicit_errors() {
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::PlanNode::Text(
            zenui::view::Read::Static(String::from("bare")),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    assert!(
        matches!(
            Scene::build(&snapshot, viewport(800.0)),
            Err(SceneError::BareRootText)
        ),
        "top-level text has no Node ID"
    );

    for tag in ["text-input", "checkbox"] {
        let tag: &'static str = tag;
        let mut app = Runtime::new();
        app.open_window("main", move |_| {
            Ok(MountPlan::new(vec![zenui::view::element(
                tag,
                Vec::new(),
                vec![zenui::view::element("text", Vec::new(), Vec::new())],
            )]))
        })
        .expect("window");
        let snapshot = app.presentation().expect("snapshot");
        match Scene::build(&snapshot, viewport(800.0)) {
            Err(SceneError::UnsupportedContent { reason, .. }) => {
                assert!(reason.contains("leaf"), "reason: {reason}");
            }
            other => panic!("expected UnsupportedContent for {tag}, got {other:?}"),
        }
    }
}

#[test]
fn a_range_selection_produces_highlight_rects() {
    let mut app = runtime();
    add(&mut app, "Alpha");
    app.input("Edit Alpha", "Alpha").expect("seed the editor");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("Edit Alpha").expect("editor").id();
    app.set_selection_node(id, 1, 3).expect("select a range");

    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("Edit Alpha")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(edit.selection(), Some((1, 3)));
    assert_eq!(edit.composition(), None);

    let scene = build_scene(&snapshot, 800.0);
    let rects: Vec<_> = scene
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == id && decoration.kind() == DecorationKind::Selection
        })
        .map(|decoration| decoration.rect())
        .collect();
    assert!(!rects.is_empty(), "a range selection is highlighted");
    let input = scene.node(id).expect("scene editor").rect();
    for rect in rects {
        assert!(rect.width > 0.0 && rect.height > 0.0);
        assert!(
            rect.x >= input.x && rect.right() <= input.right() + 0.01,
            "selection stays inside the input"
        );
    }
}

#[test]
fn composition_replaces_the_selected_range_in_the_scene() {
    let mut app = runtime();
    add(&mut app, "Alpha");
    app.input("Edit Alpha", "Alpha").expect("seed the editor");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("Edit Alpha").expect("editor").id();
    app.set_selection_node(id, 1, 3).expect("select a range");
    app.compose_start("Edit Alpha").expect("start composing");
    app.compose_update("Edit Alpha", "ni")
        .expect("update preedit");

    let snapshot = app.presentation().expect("snapshot");
    let edit = snapshot
        .find_label("Edit Alpha")
        .expect("editor")
        .edit()
        .expect("edit state");
    assert_eq!(edit.composition(), Some((1, 3)));
    assert_eq!(edit.caret(), 3, "the caret follows the preedit end");
    let scene = build_scene(&snapshot, 800.0);
    let composed: usize = scene
        .node(id)
        .expect("scene editor")
        .text()
        .iter()
        .map(|run| run.glyphs().len())
        .sum();

    // Shape the expected display text through the same pipeline.
    app.compose_cancel("Edit Alpha").expect("cancel composing");
    app.input("Edit Alpha", "Aniha")
        .expect("write the display text");
    let expected_snapshot = app.presentation().expect("snapshot");
    let expected_id = expected_snapshot
        .find_label("Edit Alpha")
        .expect("editor")
        .id();
    let expected: usize = build_scene(&expected_snapshot, 800.0)
        .node(expected_id)
        .expect("scene editor")
        .text()
        .iter()
        .map(|run| run.glyphs().len())
        .sum();
    assert!(composed > 0);
    assert_eq!(
        composed, expected,
        "preedit replaces the selected range instead of only inserting"
    );
}

#[test]
fn class_padding_and_gap_change_the_row_geometry() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-row items-center gap-3">
                <button class="px-4 py-2">"Padded"</button>
                <button>"Plain"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let padded = scene
        .node(by_text(&snapshot, "button", "Padded"))
        .expect("padded button")
        .rect();
    let plain = scene
        .node(by_text(&snapshot, "button", "Plain"))
        .expect("plain button")
        .rect();

    assert!(
        (padded.y + padded.height / 2.0 - (plain.y + plain.height / 2.0)).abs() < 0.01,
        "items-center aligns both buttons on one line: padded={padded:?} plain={plain:?}"
    );
    let gap = plain.x - (padded.x + padded.width);
    assert!((gap - 12.0).abs() < 0.5, "gap-3 leaves 12 points: {gap}");
    assert!(
        padded.width > plain.width + 4.0,
        "px-4 widens the padded button: padded={padded:?} plain={plain:?}"
    );
    assert!(
        padded.height > plain.height + 4.0,
        "py-2 makes the padded button taller: padded={padded:?} plain={plain:?}"
    );
}

#[test]
fn flex_grow_and_justify_between_use_the_remaining_space() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-row items-center justify-between">
                <button class="flex-1">"Grow"</button>
                <button>"Fixed"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let grow = scene
        .node(by_text(&snapshot, "button", "Grow"))
        .expect("grow button")
        .rect();
    let fixed = scene
        .node(by_text(&snapshot, "button", "Fixed"))
        .expect("fixed button")
        .rect();

    assert!(
        grow.width > fixed.width,
        "flex-1 takes the free space: grow={grow:?} fixed={fixed:?}"
    );
    assert!(
        (fixed.x + fixed.width - 400.0).abs() < 0.5,
        "justify-between pins the last button to the row end: fixed={fixed:?}"
    );
}

#[test]
fn paint_classes_resolve_colors_radius_and_opacity() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="bg-surface rounded-lg">
                <button class="bg-primary text-primary-foreground border border-primary rounded-md opacity-50">"Accent"</button>
                <text class="text-muted-foreground">"Muted"</text>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);

    let root = scene
        .node(snapshot.roots()[0].id().expect("root element"))
        .expect("scene root");
    let style = root.resolved_style();
    assert_eq!(
        style.background(),
        Some(token_color(ColorToken::Surface)),
        "bg-surface resolves its token through the light theme"
    );
    assert_eq!(style.radius(), 10.0, "rounded-lg is a 10-point radius");
    assert_eq!(style.opacity(), 1.0, "no opacity class means fully opaque");

    let button = scene
        .node(by_text(&snapshot, "button", "Accent"))
        .expect("accent button")
        .resolved_style();
    assert_eq!(
        button.background(),
        Some(token_color(ColorToken::Primary)),
        "bg-accent resolves the primary token in the scene"
    );
    assert_eq!(
        button.text_color(),
        Some(token_color(ColorToken::PrimaryForeground))
    );
    assert_eq!(
        button.border_color(),
        Some(token_color(ColorToken::Primary))
    );
    assert_eq!(button.border_width(), Some(1.0), "border is one point");
    assert_eq!(button.radius(), 8.0, "rounded-md is an 8-point radius");
    assert_eq!(button.opacity(), 0.5, "opacity-50 halves the element paint");

    let text = scene
        .node(by_text(&snapshot, "text", "Muted"))
        .expect("muted text")
        .resolved_style();
    assert_eq!(
        text.text_color(),
        Some(token_color(ColorToken::MutedForeground))
    );
}

#[test]
fn radius_affects_paint_only_not_geometry_or_hit_testing() {
    fn mounted(rounded: bool) -> (NodeId, Scene) {
        let mut app = Runtime::new();
        if rounded {
            app.mount(|| {
                view! { <text-input aria:label="padded" class="px-4 rounded-lg" value="abc" /> }
            })
        } else {
            app.mount(|| view! { <text-input aria:label="padded" class="px-4" value="abc" /> })
        }
        .expect("mount");
        app.focus("padded").expect("focus");
        let snapshot = app.presentation().expect("snapshot");
        let id = snapshot.find_label("padded").expect("input").id();
        (id, build_scene(&snapshot, 400.0))
    }

    let (plain_id, plain) = mounted(false);
    let (rounded_id, rounded) = mounted(true);
    let plain_input = plain.node(plain_id).expect("plain input");
    let rounded_input = rounded.node(rounded_id).expect("rounded input");

    assert_eq!(
        rounded_input.rect(),
        plain_input.rect(),
        "radius changes no layout"
    );
    assert_eq!(
        rounded.caret(rounded_id).expect("rounded caret"),
        plain.caret(plain_id).expect("plain caret"),
        "radius changes no caret geometry"
    );
    assert_eq!(
        rounded_input.resolved_style().radius(),
        10.0,
        "the rounded twin really carries a radius"
    );
    let corner = Point::new(rounded_input.rect().x + 0.5, rounded_input.rect().y + 0.5);
    assert_eq!(
        rounded.hit_test(corner),
        Some(rounded_id),
        "a click in the rounded-away corner still hits the input"
    );
}

#[test]
fn literal_colors_bypass_the_palette() {
    const STYLE: &[StyleDeclaration] = &[StyleDeclaration::new(
        Property::Background,
        StyleValue::Color(Color::Literal([12, 34, 56, 255])),
        Condition::BASE,
    )];
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::styled_element(
            "view",
            Vec::new(),
            STYLE,
            Vec::new(),
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let root = scene
        .node(snapshot.roots()[0].id().expect("root element"))
        .expect("scene root");
    assert_eq!(
        root.resolved_style().background(),
        Some(Color::Literal([12, 34, 56, 255])),
        "a literal color reaches the scene unchanged"
    );
}

#[test]
fn semantic_conditions_select_declarations_from_committed_state() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button aria:label="dead" disabled={true} class="bg-muted disabled:bg-destructive">"Dead"</button>
                <button aria:label="toggle" aria:pressed={true} class="bg-muted aria-pressed:bg-primary">"On"</button>
                <checkbox aria:label="checked" checked={true} class="bg-muted checked:bg-primary" />
                <text-input aria:label="editor" class="bg-muted focus:bg-primary" />
            </view>
        }
    })
    .expect("mount");
    app.focus("editor").expect("focus the editor");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);

    assert_eq!(
        background_by_label(&snapshot, &scene, "dead"),
        Some(token_color(ColorToken::Destructive)),
        "disabled: applies while the button is disabled"
    );
    assert_eq!(
        background_by_label(&snapshot, &scene, "toggle"),
        Some(token_color(ColorToken::Primary)),
        "aria-pressed: follows the semantic toggle"
    );
    assert_eq!(
        background_by_label(&snapshot, &scene, "checked"),
        Some(token_color(ColorToken::Primary)),
        "checked: follows the committed checkbox state"
    );
    assert_eq!(
        background_by_label(&snapshot, &scene, "editor"),
        Some(token_color(ColorToken::Primary)),
        "focus: follows the committed focus"
    );

    app.blur().expect("clear focus");
    let unfocused = app.presentation().expect("snapshot");
    let scene = build_scene(&unfocused, 400.0);
    assert_eq!(
        scene
            .node(unfocused.find_label("editor").expect("editor").id())
            .expect("editor")
            .resolved_style()
            .background(),
        Some(token_color(ColorToken::Muted)),
        "the base declaration returns once focus is gone"
    );
}

#[test]
fn condition_rank_and_source_order_break_ties() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button
                    aria:label="ranked"
                    aria:pressed={true}
                    disabled={true}
                    class="aria-pressed:bg-primary disabled:bg-destructive"
                >"Ranked"</button>
                <button
                    aria:label="tied"
                    aria:pressed={true}
                    class="aria-pressed:bg-muted aria-pressed:bg-destructive"
                >"Tied"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);

    assert_eq!(
        background_by_label(&snapshot, &scene, "ranked"),
        Some(token_color(ColorToken::Primary)),
        "aria-pressed outranks disabled even when it appears earlier"
    );
    assert_eq!(
        background_by_label(&snapshot, &scene, "tied"),
        Some(token_color(ColorToken::Destructive)),
        "equal conditions use the later source order"
    );
}

#[test]
fn stacked_conditions_need_every_layer_and_outrank_their_own_layers() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button
                    aria:label="stacked"
                    class="bg-muted dark:hover:bg-primary hover:bg-destructive"
                >"Stacked"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let button = snapshot.find_label("stacked").expect("button").id();
    let viewport = viewport(400.0);
    let background = |scene: &Scene| {
        scene
            .node(button)
            .expect("scene element")
            .resolved_style()
            .background()
    };

    let plain = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&plain),
        Some(token_color(ColorToken::Muted)),
        "两层都不成立时只有基础声明"
    );

    let hovered = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_hovered(Some(button)),
        &InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&hovered),
        Some(token_color(ColorToken::Destructive)),
        "浅色下 dark 层不成立，叠加不生效"
    );

    app.set_appearance(Appearance::Dark).expect("switch theme");
    let dark = app.presentation().expect("snapshot");
    let dark_hovered = Scene::build_with(
        &dark,
        viewport,
        &SceneEnv::default()
            .with_theme(Theme::dark())
            .with_hovered(Some(button)),
        &InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&dark_hovered),
        Some(dark_token_color(ColorToken::Primary)),
        "两层都成立时叠加胜出，即使它在源码里更早"
    );

    let dark_plain = Scene::build_with(
        &dark,
        viewport,
        &SceneEnv::default().with_theme(Theme::dark()),
        &InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&dark_plain),
        Some(dark_token_color(ColorToken::Muted)),
        "只有 dark 成立时叠加仍然不生效"
    );
}

#[test]
fn stacks_with_the_same_layers_break_ties_by_source_order() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <button
                aria:label="permuted"
                class="dark:hover:bg-primary hover:dark:bg-destructive"
            >"Permuted"</button>
        }
    })
    .expect("mount");
    app.set_appearance(Appearance::Dark).expect("switch theme");
    let snapshot = app.presentation().expect("snapshot");
    let button = snapshot.find_label("permuted").expect("button").id();
    let scene = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default()
            .with_theme(Theme::dark())
            .with_hovered(Some(button)),
        &InteractionPaths::default(),
    )
    .expect("scene");

    assert_eq!(
        scene
            .node(button)
            .expect("scene element")
            .resolved_style()
            .background(),
        Some(dark_token_color(ColorToken::Destructive)),
        "同一组层的不同书写顺序 rank 相同，按源码顺序决胜"
    );
}

#[test]
fn stacked_conditions_short_circuit_in_written_order() {
    // 主题缺 `breakpoint.sm`：sm 层求值会报缺失 token，hover 层不会。
    let light = Theme::light();
    let mut theme = Theme::empty();
    for descriptor in zenui::style::token::TOKENS {
        let id = descriptor.id();
        if id == TokenId::Breakpoint(zenui::style::Breakpoint::Small.token()) {
            continue;
        }
        theme
            .set(id, light.get(id).expect("the light theme is complete"))
            .expect("value kind matches");
    }
    let build = |snapshot: &PresentationSnapshot, hovered: Option<NodeId>| {
        let mut env = SceneEnv::default().with_theme(theme.clone());
        if let Some(node) = hovered {
            env = env.with_hovered(Some(node));
        }
        Scene::build_with(
            snapshot,
            viewport(400.0),
            &env,
            &InteractionPaths::default(),
        )
    };

    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="hover-first" class="hover:sm:bg-accent" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let hover_first = snapshot.find_label("hover-first").expect("view").id();
    assert!(
        build(&snapshot, None).is_ok(),
        "hover 层先求值并短路，未悬停时不触碰缺失的断点 token"
    );
    assert!(
        matches!(
            build(&snapshot, Some(hover_first)),
            Err(SceneError::MissingStyleToken { node, .. }) if node == hover_first
        ),
        "hover 成立后才求值 sm 层"
    );

    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="size-first" class="sm:hover:bg-accent" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let size_first = snapshot.find_label("size-first").expect("view").id();
    assert!(
        matches!(
            build(&snapshot, None),
            Err(SceneError::MissingStyleToken { node, .. }) if node == size_first
        ),
        "sm 在前时先求值，缺失的断点 token 立即报错"
    );
}

#[test]
fn the_demo_filters_show_their_selected_style_and_still_filter() {
    let mut app = runtime();
    add(&mut app, "A");
    app.change("Complete A", true).expect("complete A");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    assert_eq!(
        background_by_text(&snapshot, &scene, "All"),
        Some(token_color(ColorToken::Primary)),
        "the selected filter uses the primary token"
    );
    assert_eq!(
        background_by_text(&snapshot, &scene, "Active"),
        Some(token_color(ColorToken::Muted)),
        "an unselected filter uses the muted token"
    );

    app.click_text("Active").expect("filter active");
    let filtered = app.presentation().expect("snapshot");
    assert!(
        filtered.find_label("Complete A").is_none(),
        "aria-pressed styling leaves the toggle semantics intact"
    );
    let scene = build_scene(&filtered, 800.0);
    assert_eq!(
        scene
            .node(by_text(&filtered, "button", "Active"))
            .expect("Active")
            .resolved_style()
            .background(),
        Some(token_color(ColorToken::Primary)),
        "the newly selected filter gains the primary token"
    );
}

#[test]
fn inline_styles_beat_class_base_and_state_variants() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <button
                aria:label="styled"
                disabled={true}
                class="bg-muted disabled:bg-destructive"
                style:background={once(Color::Token(ColorToken::Primary))}
                style:opacity={once(Opacity::percent(75))}
            >"Styled"</button>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let style = scene
        .node(snapshot.find_label("styled").expect("button").id())
        .expect("button")
        .resolved_style();
    assert_eq!(
        style.background(),
        Some(token_color(ColorToken::Primary)),
        "an inline token declaration beats a higher-rank class variant"
    );
    assert_eq!(style.opacity(), 0.75, "inline opacity resolves in place");
}

#[test]
fn px_and_em_widths_produce_expected_geometry() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-row">
                <view aria:label="px" style:width={once(px(100.0))} />
                <view aria:label="em" style:width={once(em(2.0))} />
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let width = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
            .rect()
            .width
    };
    assert!((width("px") - 100.0).abs() < 0.01, "px is logical points");
    assert!(
        (width("em") - 32.0).abs() < 0.01,
        "em resolves against the 16-point font size"
    );
}

#[test]
fn the_demo_completed_row_text_follows_a_memo_driven_style() {
    let mut app = runtime();
    add(&mut app, "A");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let tint = |scene: &Scene, snapshot: &PresentationSnapshot| {
        scene
            .node(by_text(snapshot, "text", "A"))
            .expect("row text")
            .resolved_style()
            .text_color()
    };
    assert_eq!(
        tint(&scene, &snapshot),
        Some(token_color(ColorToken::Foreground)),
        "an active row uses the default foreground token"
    );

    app.change("Complete A", true).expect("complete A");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    assert_eq!(
        tint(&scene, &snapshot),
        Some(token_color(ColorToken::MutedForeground)),
        "the memo-driven style follows the completed state"
    );
}

#[test]
fn text_classes_change_glyph_size_height_and_caret_geometry() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <text aria:label="small" class="text-sm">"Small"</text>
                <text aria:label="large" class="text-lg">"Large"</text>
                <text aria:label="base-text" class="text-lg text-base">"Base"</text>
                <button aria:label="bold" class="font-semibold">"Bold"</button>
                <button aria:label="normal" class="font-semibold font-normal">"Normal"</button>
                <text-input aria:label="base" value="abc" />
                <text-input aria:label="large-input" class="text-xl" value="abc" />
                <view aria:label="em" class="text-lg" style:width={once(em(2.0))} />
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let element = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
    };
    let font_size = |label: &str| element(label).text()[0].font_size();

    assert_eq!(font_size("small"), 12.0, "text-sm shapes at 12 points");
    assert_eq!(font_size("large"), 16.0, "text-lg shapes at 16 points");
    assert_eq!(
        font_size("base-text"),
        14.0,
        "a later text-base overrides text-lg"
    );
    assert!(
        element("large").rect().height > element("small").rect().height,
        "measurement follows the larger font"
    );
    assert_eq!(
        element("bold").resolved_style().font_weight(),
        600,
        "font-semibold sets the weight"
    );
    assert_eq!(
        element("normal").resolved_style().font_weight(),
        400,
        "a later font-normal overrides font-semibold"
    );
    assert!(
        element("bold")
            .text()
            .first()
            .is_some_and(|run| !run.glyphs().is_empty()),
        "the weighted label still shapes glyphs"
    );
    assert!(
        (element("em").rect().width - 32.0).abs() < 0.01,
        "em resolves against the element's 16-point font"
    );

    let caret_height = |app: &mut Runtime, label: &str| {
        app.focus(label).expect("focus");
        let snapshot = app.presentation().expect("snapshot");
        let scene = build_scene(&snapshot, 400.0);
        let id = snapshot.find_label(label).expect("input").id();
        scene.caret(id).expect("caret").height
    };
    let base = caret_height(&mut app, "base");
    let large = caret_height(&mut app, "large-input");
    assert!(
        large > base,
        "the caret grows with the font: base={base} large={large}"
    );
}

#[test]
fn the_demo_count_and_add_button_use_text_utilities() {
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let count = scene
        .node(by_text(&snapshot, "text", "0 remaining"))
        .expect("count label");
    assert_eq!(
        count.resolved_style().font_size(),
        12.0,
        "the remaining count uses text-sm"
    );
    let add = scene
        .node(by_text(&snapshot, "button", "Add"))
        .expect("Add button");
    assert_eq!(
        add.resolved_style().font_weight(),
        600,
        "the primary button uses font-semibold"
    );
}

#[test]
fn pointer_and_modality_conditions_select_from_the_scene_environment() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button
                    aria:label="feedback"
                    class="bg-muted hover:bg-muted-hover active:bg-muted-pressed"
                >"Hover"</button>
                <text-input aria:label="editor" class="bg-muted focus-visible:bg-primary" />
            </view>
        }
    })
    .expect("mount");
    app.focus("editor").expect("focus the editor");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = viewport(400.0);
    let button = snapshot.find_label("feedback").expect("button").id();
    let editor = snapshot.find_label("editor").expect("editor").id();
    let background = |scene: &Scene, node| {
        scene
            .node(node)
            .expect("scene element")
            .resolved_style()
            .background()
    };

    let plain = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&plain, button),
        Some(token_color(ColorToken::Muted))
    );
    assert_eq!(
        background(&plain, editor),
        Some(token_color(ColorToken::Muted)),
        "focus alone is not focus-visible"
    );

    let hovered = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_hovered(Some(button)),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&hovered, button),
        Some(token_color(ColorToken::MutedHover))
    );
    assert!(hovered.node(button).expect("button").hovered());
    assert!(!hovered.node(button).expect("button").pointer_pressed());

    let pressed = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default()
            .with_hovered(Some(button))
            .with_pressed(Some(button)),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&pressed, button),
        Some(token_color(ColorToken::MutedPressed)),
        "active outranks hover"
    );
    assert!(pressed.node(button).expect("button").pointer_pressed());

    let keyboard = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_focus_visible(true),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        background(&keyboard, editor),
        Some(token_color(ColorToken::Primary)),
        "focus-visible follows the host modality"
    );
}

#[test]
fn dark_conditions_follow_the_snapshot_appearance() {
    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="themed" class="bg-surface dark:bg-accent" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = viewport(400.0);
    let id = snapshot.find_label("themed").expect("themed view").id();
    let light = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        light
            .node(id)
            .expect("element")
            .resolved_style()
            .background(),
        Some(token_color(ColorToken::Surface))
    );

    app.set_appearance(Appearance::Dark).expect("switch theme");
    let dark = app.presentation().expect("snapshot");
    assert_eq!(dark.appearance(), Appearance::Dark);
    // 外观驱动 `dark:` 条件，主题提供 token 取值；宿主把两者一起切换。
    let scene = Scene::build_with(
        &dark,
        viewport,
        &SceneEnv::default().with_theme(Theme::dark()),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert_eq!(
        scene
            .node(id)
            .expect("element")
            .resolved_style()
            .background(),
        Some(dark_token_color(ColorToken::Primary)),
        "dark: declarations follow the committed appearance"
    );
}

#[test]
fn a_mismatched_style_declaration_is_an_explicit_error() {
    const STYLE: &[StyleDeclaration] = &[StyleDeclaration::new(
        Property::Gap,
        StyleValue::Row,
        Condition::BASE,
    )];
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::styled_element(
            "view",
            Vec::new(),
            STYLE,
            Vec::new(),
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let node = snapshot.roots()[0].id().expect("root element");
    match Scene::build(&snapshot, viewport(800.0)) {
        Err(SceneError::UnsupportedStyle {
            node: failed,
            property,
            value,
        }) => {
            assert_eq!(failed, node);
            assert_eq!((property, value), (Property::Gap, StyleValue::Row));
        }
        other => panic!("expected UnsupportedStyle, got {other:?}"),
    }
}

#[test]
fn a_state_variant_cannot_set_a_layout_property() {
    const STYLE: &[StyleDeclaration] = &[StyleDeclaration::new(
        Property::PaddingX,
        StyleValue::Points(8),
        Condition::FOCUS,
    )];
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::styled_element(
            "view",
            Vec::new(),
            STYLE,
            Vec::new(),
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let node = snapshot.roots()[0].id().expect("root element");
    // 失效的条件同样被拒绝：错误不能取决于当前瞬态。
    match Scene::build(&snapshot, viewport(800.0)) {
        Err(SceneError::UnsupportedStyle {
            node: failed,
            property,
            value,
        }) => {
            assert_eq!(failed, node);
            assert_eq!(
                (property, value),
                (Property::PaddingX, StyleValue::Points(8))
            );
        }
        other => panic!("expected UnsupportedStyle, got {other:?}"),
    }
}

#[test]
fn class_padding_moves_the_text_origin_but_keeps_the_hit_area() {
    let mut app = Runtime::new();
    app.mount(|| view! { <text-input aria:label="padded" class="px-4" value="abc" /> })
        .expect("mount");
    app.focus("padded").expect("focus");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let id = snapshot.find_label("padded").expect("input").id();
    let input = scene.node(id).expect("scene input");
    let rect = input.rect();
    let origin = rect.x + 1.0 + 16.0;
    let caret = scene.caret(id).expect("caret");
    assert!(
        (caret.x - origin).abs() < 0.5,
        "px-4 offsets the caret past border and padding: {caret:?} rect={rect:?}"
    );
    let glyph_x = input
        .text()
        .iter()
        .flat_map(|run| run.glyphs())
        .map(|glyph| glyph.x)
        .fold(f32::INFINITY, f32::min);
    assert!(
        (glyph_x - origin).abs() < 1.0,
        "the value starts after the padding: {glyph_x} vs {origin}"
    );

    let in_padding = Point::new(rect.x + 4.0, rect.y + rect.height / 2.0);
    assert_eq!(
        scene.hit_test(in_padding),
        Some(id),
        "the padded border box stays clickable"
    );
    assert_eq!(
        input.caret_index(in_padding),
        Some(0),
        "a click in the left padding clamps to the value start"
    );
}

#[test]
fn full_width_spans_the_row() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex-row items-center">
                <button class="w-full">"Wide"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let wide = scene
        .node(by_text(&snapshot, "button", "Wide"))
        .expect("wide button")
        .rect();

    assert!(
        (wide.width - 400.0).abs() < 0.5,
        "w-full spans the row: {wide:?}"
    );
}

fn scene_fingerprint(scene: &Scene) -> String {
    let mut out = format!(
        "viewport={:?} caret={}\n",
        scene.viewport(),
        scene.caret_visible()
    );
    for element in scene.elements() {
        out.push_str(&format!(
            "element {:?} {:?} rect={:?} visual={:?} style={:?} disabled={}\n",
            element.id(),
            element.tag(),
            element.rect(),
            element.visual(),
            element.resolved_style(),
            element.disabled()
        ));
        for run in element.text() {
            out.push_str(&format!(
                "run size={} coords={:?}\n",
                run.font_size(),
                run.normalized_coords()
            ));
            for glyph in run.glyphs() {
                out.push_str(&format!(
                    "glyph {} {} {} {}\n",
                    glyph.id, glyph.x, glyph.y, glyph.advance
                ));
            }
        }
    }
    for decoration in scene.decorations() {
        out.push_str(&format!("decoration {decoration:?}\n"));
    }
    out
}

#[test]
fn a_scene_cache_reuses_layouts_without_changing_the_scene() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    add(&mut app, "Read docs");
    app.input("What needs to be done?", "draft").expect("draft");
    let snapshot = app.presentation().expect("snapshot");
    let base_viewport = viewport(800.0);

    let fresh = Scene::build(&snapshot, base_viewport).expect("fresh scene");
    let mut cache = SceneCache::new();
    let first = Scene::build_cached(
        &snapshot,
        base_viewport,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
        &mut cache,
    )
    .expect("cached scene");
    let second = Scene::build_cached(
        &snapshot,
        base_viewport,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
        &mut cache,
    )
    .expect("cached scene again");
    let fingerprint = scene_fingerprint(&fresh);
    assert_eq!(fingerprint, scene_fingerprint(&first));
    assert_eq!(fingerprint, scene_fingerprint(&second));

    app.input("What needs to be done?", "changed")
        .expect("changed draft");
    let changed = app.presentation().expect("snapshot");
    let cached = Scene::build_cached(
        &changed,
        base_viewport,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
        &mut cache,
    )
    .expect("cached changed scene");
    let fresh = Scene::build(&changed, base_viewport).expect("fresh changed scene");
    let changed_fingerprint = scene_fingerprint(&fresh);
    assert_eq!(changed_fingerprint, scene_fingerprint(&cached));
    assert_ne!(
        fingerprint, changed_fingerprint,
        "the changed draft produces different glyphs"
    );

    let narrow = viewport(500.0);
    let cached = Scene::build_cached(
        &changed,
        narrow,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
        &mut cache,
    )
    .expect("cached narrow scene");
    let fresh = Scene::build(&changed, narrow).expect("fresh narrow scene");
    assert_eq!(
        scene_fingerprint(&fresh),
        scene_fingerprint(&cached),
        "a different width hits a different shaped layout"
    );
}

fn row(index: usize) -> zenui::view::PlanNode {
    zenui::view::element(
        "view",
        vec![zenui::view::semantic_role(Role::ListItem)],
        vec![zenui::view::element(
            "text",
            vec![zenui::view::semantic_label(zenui::once(format!(
                "row-{index:03}"
            )))],
            vec![zenui::view::PlanNode::Text(zenui::view::Read::from(
                zenui::once(format!("row {index:03}")),
            ))],
        )],
    )
}

fn tall_app(rows: usize) -> Runtime {
    let mut app = Runtime::new();
    app.mount(move || {
        let rows: Vec<zenui::view::PlanNode> = (0..rows).map(row).collect();
        Ok(MountPlan::new(vec![zenui::view::element(
            "view",
            Vec::new(),
            rows,
        )]))
    })
    .expect("mount the tall list");
    app
}

/// 与 `Scene::hit_test` 的旧实现相同的全量反向扫描，作为可见索引的对照组。
fn full_reverse_hit(scene: &Scene, point: Point) -> Option<NodeId> {
    let viewport = scene.viewport();
    let inside = point.x >= 0.0
        && point.x < viewport.width()
        && point.y >= 0.0
        && point.y < viewport.height();
    inside
        .then(|| {
            scene
                .elements()
                .iter()
                .rev()
                .find(|element| element.rect().contains(point))
        })
        .flatten()
        .map(SceneElement::id)
}

#[test]
fn scroll_translates_every_rect_and_reports_extent() {
    let app = tall_app(500);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
    let base = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
        &mut SceneCache::new(),
    )
    .expect("base scene");
    let max = base.max_scroll_offset();
    assert!(max > 0, "500 rows overflow 700 points: {max}");
    assert_eq!(base.scroll_offset(), 0);
    assert_eq!(base.content_extent().width, 900.0);
    assert!(base.content_extent().height >= 700.0);

    let offset = max / 2;
    let scrolled = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(offset),
        &zenui_render::InteractionPaths::default(),
        &mut SceneCache::new(),
    )
    .expect("scrolled scene");
    assert_eq!(scrolled.scroll_offset(), offset);
    assert_eq!(scrolled.max_scroll_offset(), max);
    assert_eq!(scrolled.content_extent(), base.content_extent());
    assert_eq!(scrolled.elements().len(), base.elements().len());

    for (unscrolled, translated) in base.elements().iter().zip(scrolled.elements()) {
        assert_eq!(unscrolled.id(), translated.id());
        assert_eq!(unscrolled.rect().x, translated.rect().x);
        assert_eq!(unscrolled.rect().width, translated.rect().width);
        assert_eq!(unscrolled.rect().height, translated.rect().height);
        assert!(
            (unscrolled.rect().y - translated.rect().y - offset as f32).abs() < 0.001,
            "{} did not move by exactly {offset}: {:?} -> {:?}",
            unscrolled.tag(),
            unscrolled.rect(),
            translated.rect()
        );
    }
}

#[test]
fn scroll_clamps_requests_to_the_content_extent() {
    let app = tall_app(60);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
    let base = Scene::build(&snapshot, viewport).expect("base scene");
    let max = base.max_scroll_offset();
    assert_eq!(max, (base.content_extent().height - 700.0) as i32);
    assert!(max > 0);

    let overscrolled = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(max + 10_000),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("overscrolled scene");
    assert_eq!(overscrolled.scroll_offset(), max);
    let at_max = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(max),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("max scene");
    assert_eq!(
        scene_fingerprint(&overscrolled),
        scene_fingerprint(&at_max),
        "the clamped geometry uses max, not the requested offset"
    );

    let clamped_low = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(-10_000),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("negative scroll scene");
    assert_eq!(clamped_low.scroll_offset(), 0);
    assert_eq!(scene_fingerprint(&clamped_low), scene_fingerprint(&base));

    let mut short = Runtime::new();
    short
        .mount(|| {
            Ok(MountPlan::new(vec![zenui::view::element(
                "view",
                Vec::new(),
                Vec::new(),
            )]))
        })
        .expect("mount short content");
    let short_snapshot = short.presentation().expect("snapshot");
    let fits = Scene::build_with(
        &short_snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(500),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("fitting scene");
    assert_eq!(fits.max_scroll_offset(), 0);
    assert_eq!(fits.scroll_offset(), 0);
    assert_eq!(fits.content_extent().height, 700.0);
    assert_eq!(
        scene_fingerprint(&fits),
        scene_fingerprint(&Scene::build(&short_snapshot, viewport).expect("default scene")),
        "a clamped zero offset matches the default environment"
    );

    for (width, height, scale) in [(910.6667, 467.3333, 1.5), (900.5, 700.5, 1.0)] {
        let fractional = Viewport::new(width, height, scale).expect("fractional viewport");
        let scene = Scene::build(&short_snapshot, fractional).expect("fractional scene");
        assert_eq!(
            scene.content_extent().width,
            fractional.width(),
            "the extent keeps the exact logical viewport width"
        );
        assert!(
            scene.content_extent().height >= fractional.height(),
            "the extent is never shorter than the viewport: {:?} vs {}",
            scene.content_extent(),
            fractional.height()
        );
        assert_eq!(scene.max_scroll_offset(), 0);
    }
}

#[test]
fn the_scrollbar_track_and_thumb_follow_the_scroll_metrics() {
    let app = tall_app(500);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
    let top = Scene::build(&snapshot, viewport).expect("top scene");
    let max = top.max_scroll_offset();
    let content = top.content_extent().height;

    let bar = top
        .scrollbar()
        .expect("overflowing content has a scrollbar");
    assert_eq!(bar.track(), Rect::new(888.0, 4.0, 8.0, 692.0));
    assert_eq!(bar.thumb().x, 888.0);
    assert_eq!(bar.thumb().width, 8.0);
    assert_eq!(
        bar.thumb().y,
        4.0,
        "the top offset puts the thumb at the top"
    );
    let expected_thumb = 692.0 * 700.0 / content;
    assert!(
        (bar.thumb().height - expected_thumb).abs() < 0.001,
        "the thumb is proportional to the viewport: {} vs {expected_thumb}",
        bar.thumb().height
    );
    assert!(bar.thumb().bottom() < bar.track().bottom());
    assert!(bar.hit(Point::new(892.0, 300.0)));
    assert!(
        !bar.hit(Point::new(880.0, 300.0)),
        "the overlay is 8 points wide"
    );
    assert!(
        !bar.hit(Point::new(892.0, 2.0)),
        "the inset is not part of the track"
    );

    let middle = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(max / 2),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("middle scene");
    let middle_bar = middle.scrollbar().expect("middle scrollbar");
    let travel = middle_bar.track().height - middle_bar.thumb().height;
    let expected_y = 4.0 + travel * (max / 2) as f32 / max as f32;
    assert!(
        (middle_bar.thumb().y - expected_y).abs() < 0.001,
        "the thumb position follows the applied offset: {} vs {expected_y}",
        middle_bar.thumb().y
    );

    let bottom = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(max),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("bottom scene");
    let bottom_bar = bottom.scrollbar().expect("bottom scrollbar");
    assert!(
        (bottom_bar.thumb().bottom() - bottom_bar.track().bottom()).abs() < 0.001,
        "the maximum offset puts the thumb at the bottom"
    );
    assert_eq!(bottom_bar.thumb().height, bar.thumb().height);
}

#[test]
fn the_scrollbar_is_absent_when_content_fits_and_adds_no_element() {
    let mut short = Runtime::new();
    short
        .mount(|| {
            Ok(MountPlan::new(vec![zenui::view::element(
                "view",
                Vec::new(),
                Vec::new(),
            )]))
        })
        .expect("mount short content");
    let short_snapshot = short.presentation().expect("snapshot");
    let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
    let fits = Scene::build(&short_snapshot, viewport).expect("fitting scene");
    assert_eq!(fits.scrollbar(), None);

    let app = tall_app(500);
    let snapshot = app.presentation().expect("snapshot");
    let top = Scene::build(&snapshot, viewport).expect("top scene");
    let scrolled = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(top.max_scroll_offset()),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scrolled scene");
    assert_eq!(
        top.elements().len(),
        scrolled.elements().len(),
        "the scrollbar adds no scene element"
    );
    let ids: Vec<NodeId> = top.elements().iter().map(SceneElement::id).collect();
    let scrolled_ids: Vec<NodeId> = scrolled.elements().iter().map(SceneElement::id).collect();
    assert_eq!(ids, scrolled_ids, "scrolling keeps every Node ID");
    // 覆盖层不参与普通命中：bar 报告命中优先，而元素命中仍按场景解析。
    let point = Point::new(892.0, 350.0);
    let bar = top.scrollbar().expect("scrollbar");
    assert!(bar.hit(point));
    let hit = top
        .hit_test(point)
        .expect("the overlay does not mask element hits");
    assert!(top.node(hit).expect("hit element").rect().contains(point));
}

#[test]
fn the_scrollbar_thumb_has_a_documented_minimum() {
    let app = tall_app(2000);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(900.0, 200.0, 1.0).expect("small viewport");
    let scene = Scene::build(&snapshot, viewport).expect("scene");
    assert!(scene.max_scroll_offset() > 0);
    let bar = scene.scrollbar().expect("scrollbar");
    assert_eq!(bar.thumb().height, 24.0, "the minimum thumb is 24 points");
    assert!(bar.thumb().height <= bar.track().height);

    let narrow = Viewport::new(10.0, 200.0, 1.0).expect("narrow viewport");
    let narrow_scene = Scene::build_with(
        &snapshot,
        narrow,
        &SceneEnv::default().with_scroll_offset(0),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("narrow scene");
    assert_eq!(
        narrow_scene.scrollbar(),
        None,
        "a viewport narrower than the overlay has no scrollbar"
    );

    let short = Viewport::new(900.0, 30.0, 1.0).expect("short viewport");
    let short_scene = Scene::build(&snapshot, short).expect("short scene");
    assert!(
        short_scene.max_scroll_offset() > 0,
        "the short viewport still has scrollable content"
    );
    assert_eq!(
        short_scene.scrollbar(),
        None,
        "a track shorter than the minimum thumb has no scrollbar"
    );

    let full_track = Viewport::new(900.0, 32.0, 1.0).expect("full-track viewport");
    let full_track_scene = Scene::build(&snapshot, full_track).expect("full-track scene");
    assert!(
        full_track_scene.max_scroll_offset() > 0,
        "the 32-point viewport still has scrollable content"
    );
    assert_eq!(
        full_track_scene.scrollbar(),
        None,
        "a thumb that fills the whole track has no drag travel"
    );
}

#[test]
fn a_zero_area_viewport_culls_everything_and_hit_tests_nothing() {
    let mut app = Runtime::new();
    app.mount(|| {
        let input = zenui::view::styled_element(
            "text-input",
            vec![
                zenui::view::semantic_label("editor"),
                zenui::view::attr("value", "Alpha"),
            ],
            &[],
            vec![zenui::view::style_width(zenui::once(px(100.0)))],
            Vec::new(),
        );
        let parent = zenui::view::element(
            "view",
            vec![zenui::view::semantic_role(Role::Group)],
            vec![input],
        );
        Ok(MountPlan::new(vec![parent]))
    })
    .expect("mount an overhanging input");
    app.focus("editor").expect("focus the editor");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("editor").expect("editor").id();
    let viewport = Viewport::new(0.0, 0.0, 1.0).expect("zero viewport");
    let scene = Scene::build(&snapshot, viewport).expect("zero scene");

    assert_eq!(
        scene.max_scroll_offset(),
        scene.content_extent().height as i32
    );
    assert!(
        scene
            .node(id)
            .expect("the input keeps its rect")
            .text()
            .is_empty(),
        "no text is shaped into a zero-area viewport"
    );
    assert!(scene.caret(id).is_none());
    assert_eq!(scene.hit_test(Point::new(0.0, 0.0)), None);
    assert_eq!(
        scene.visible_elements().count(),
        0,
        "a zero-area viewport has no visible elements"
    );

    let scrolled = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(scene.max_scroll_offset()),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scrolled zero scene");
    assert!(scrolled.node(id).expect("input").text().is_empty());
    assert!(scrolled.caret(id).is_none());
    assert_eq!(scrolled.hit_test(Point::new(0.0, 0.0)), None);

    for (width, height) in [(400.0, 0.0), (0.0, 400.0)] {
        let viewport = Viewport::new(width, height, 1.0).expect("one empty axis");
        let base = Scene::build(&snapshot, viewport).expect("base scene");
        let offset = base.max_scroll_offset() / 2;
        let straddling = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default().with_scroll_offset(offset),
            &zenui_render::InteractionPaths::default(),
        )
        .expect("straddling scene");
        assert!(
            straddling.node(id).expect("input").text().is_empty(),
            "a zero {width}x{height} viewport shapes nothing"
        );
        assert!(straddling.caret(id).is_none());
        assert_eq!(straddling.hit_test(Point::new(0.0, 0.0)), None);
        assert_eq!(
            straddling.visible_elements().count(),
            0,
            "a zero {width}x{height} viewport has no visible elements"
        );
    }
}

#[test]
fn scroll_culls_runs_and_moves_caret_and_decorations() {
    let mut app = Runtime::new();
    app.mount(|| {
        let mut rows = vec![zenui::view::element(
            "text-input",
            vec![
                zenui::view::semantic_label("editor"),
                zenui::view::attr("value", "Alpha"),
            ],
            Vec::new(),
        )];
        rows.extend((0..80).map(row));
        Ok(MountPlan::new(vec![zenui::view::element(
            "view",
            Vec::new(),
            rows,
        )]))
    })
    .expect("mount the list with an editor");
    app.focus("editor").expect("focus the editor");
    let id = app
        .presentation()
        .expect("snapshot")
        .find_label("editor")
        .expect("editor")
        .id();
    app.set_selection_node(id, 1, 3).expect("select a range");

    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
    let base = Scene::build(&snapshot, viewport).expect("base scene");
    let base_input = base.node(id).expect("editor");
    let base_rect = base_input.rect();
    assert!(!base_input.text().is_empty(), "the visible input shapes");
    let base_caret = base.caret(id).expect("caret");
    let base_selection: Vec<_> = base
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == id && decoration.kind() == DecorationKind::Selection
        })
        .map(|decoration| decoration.rect())
        .collect();
    assert!(!base_selection.is_empty(), "the selection is decorated");

    let partly = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(8),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("partly scrolled scene");
    let partly_input = partly.node(id).expect("editor");
    assert!(
        !partly_input.text().is_empty(),
        "a partially visible input still shapes"
    );
    let base_glyphs: usize = base_input.text().iter().map(|run| run.glyphs().len()).sum();
    let partly_glyphs: usize = partly_input
        .text()
        .iter()
        .map(|run| run.glyphs().len())
        .sum();
    assert_eq!(
        partly_glyphs, base_glyphs,
        "partial visibility shapes the whole display text"
    );
    let base_run = base_input.text().first().expect("base run");
    let partly_run = partly_input.text().first().expect("partial run");
    assert!((partly_run.baseline() - (base_run.baseline() - 8.0)).abs() < 0.001);
    let base_glyph = base_run.glyphs().first().expect("base glyph");
    let partly_glyph = partly_run.glyphs().first().expect("partial glyph");
    assert_eq!(partly_glyph.x, base_glyph.x);
    assert!((partly_glyph.y - (base_glyph.y - 8.0)).abs() < 0.001);
    assert!((partly.caret(id).expect("caret").y - (base_caret.y - 8.0)).abs() < 0.001);
    assert!(
        (partly
            .node(id)
            .expect("editor")
            .caret_at_value(1)
            .expect("caret stop")
            .y
            - (base_input.caret_at_value(1).expect("caret stop").y - 8.0))
            .abs()
            < 0.001,
        "IME caret stops translate with the input"
    );
    let partly_selection: Vec<_> = partly
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == id && decoration.kind() == DecorationKind::Selection
        })
        .map(|decoration| decoration.rect())
        .collect();
    assert_eq!(partly_selection.len(), base_selection.len());
    for (before, after) in base_selection.iter().zip(partly_selection) {
        assert!((after.y - (before.y - 8.0)).abs() < 0.001);
    }

    let offscreen = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(100),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scrolled scene");
    let input = offscreen.node(id).expect("offscreen rect is kept");
    assert!(input.text().is_empty(), "offscreen runs are culled");
    assert!(input.caret_at_value(1).is_none());
    assert!(offscreen.caret(id).is_none(), "offscreen caret is culled");
    assert!(
        offscreen
            .decorations()
            .iter()
            .all(|decoration| decoration.node() != id),
        "offscreen decorations are culled"
    );
    assert_eq!(input.rect().y, base_rect.y - 100.0);

    let visible_row = snapshot.find_label("row-007").expect("lower row").id();
    let scrolled_row = offscreen.node(visible_row).expect("visible row");
    assert!(
        !scrolled_row.text().is_empty(),
        "a row translated into the viewport shapes"
    );
    let base_row = base.node(visible_row).expect("visible row");
    let base_run = base_row.text().first().expect("base row run");
    let scrolled_run = scrolled_row.text().first().expect("scrolled row run");
    assert!((scrolled_run.baseline() - (base_run.baseline() - 100.0)).abs() < 0.001);
    let base_glyph = base_run.glyphs().first().expect("base row glyph");
    let scrolled_glyph = scrolled_run.glyphs().first().expect("scrolled glyph");
    assert_eq!(scrolled_glyph.x, base_glyph.x);
    assert!((scrolled_glyph.y - (base_glyph.y - 100.0)).abs() < 0.001);

    app.compose_start("editor").expect("start composing");
    app.compose_update("editor", "ni").expect("update preedit");
    let composing = app.presentation().expect("snapshot");
    let underlines = |scene: &Scene| -> Vec<Rect> {
        scene
            .decorations()
            .iter()
            .filter(|decoration| {
                decoration.node() == id && decoration.kind() == DecorationKind::PreeditUnderline
            })
            .map(|decoration| decoration.rect())
            .collect()
    };
    let comp_base = Scene::build(&composing, viewport).expect("base composition");
    let base_underlines = underlines(&comp_base);
    assert!(!base_underlines.is_empty(), "the preedit is underlined");
    let comp_partly = Scene::build_with(
        &composing,
        viewport,
        &SceneEnv::default().with_scroll_offset(8),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("partly scrolled composition");
    let partly_underlines = underlines(&comp_partly);
    assert_eq!(partly_underlines.len(), base_underlines.len());
    for (before, after) in base_underlines.iter().zip(partly_underlines) {
        assert!((after.y - (before.y - 8.0)).abs() < 0.001);
    }
    let comp_caret = comp_partly.caret(id).expect("composition caret");
    assert!(
        comp_partly
            .node(id)
            .expect("editor")
            .caret_index(Point::new(
                comp_caret.x,
                comp_caret.y + comp_caret.height / 2.0
            ))
            .is_some(),
        "caret mapping works for a scrolled composition"
    );
    let comp_offscreen = Scene::build_with(
        &composing,
        viewport,
        &SceneEnv::default().with_scroll_offset(100),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("offscreen composition");
    assert!(underlines(&comp_offscreen).is_empty());
    assert!(comp_offscreen.caret(id).is_none());
}

#[test]
fn scroll_hit_testing_uses_translated_geometry_and_stays_inside_the_viewport() {
    let app = tall_app(80);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
    let scene = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(100),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scrolled scene");

    let row = snapshot.find_label("row-007").expect("visible row").id();
    let rect = scene.node(row).expect("visible row").rect();
    let center = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    assert_eq!(scene.hit_test(center), Some(row));

    let partial = Point::new(10.0, 1.0);
    let hit = scene
        .hit_test(partial)
        .expect("a partially visible element is hit");
    let hit_rect = scene.node(hit).expect("hit element").rect();
    assert!(
        hit_rect.y < 0.0 && hit_rect.contains(partial),
        "the hit is the visible part of a translated element: {hit_rect:?}"
    );
    assert_eq!(
        scene.hit_test(Point::new(10.0, -1.0)),
        None,
        "a translated root must not be hit above the viewport"
    );
    assert_eq!(
        scene.hit_test(Point::new(10.0, 300.0)),
        None,
        "the half-open viewport bottom is not hit"
    );
}

#[test]
fn the_visible_index_keeps_paint_order_and_offscreen_elements_queryable() {
    let app = tall_app(80);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
    let scene = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(100),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scrolled scene");

    let expected: Vec<NodeId> = scene
        .elements()
        .iter()
        .filter(|element| {
            let rect = element.rect();
            rect.right() > 0.0
                && rect.x < viewport.width()
                && rect.bottom() > 0.0
                && rect.y < viewport.height()
        })
        .map(SceneElement::id)
        .collect();
    let visible: Vec<NodeId> = scene.visible_elements().map(SceneElement::id).collect();
    assert_eq!(visible, expected, "the index filters in paint order");
    assert!(
        visible.len() < scene.elements().len(),
        "offscreen elements stay in the scene but leave the index: {} vs {}",
        visible.len(),
        scene.elements().len()
    );

    let offscreen = scene
        .elements()
        .iter()
        .find(|element| {
            !visible.contains(&element.id()) && element.rect().height > 0.0 && {
                let rect = element.rect();
                rect.bottom() <= 0.0 || rect.y >= viewport.height()
            }
        })
        .expect("a vertically offscreen element");
    let id = offscreen.id();
    let rect = offscreen.rect();
    assert_eq!(
        scene.node(id).expect("offscreen element").rect(),
        rect,
        "node() still returns every committed element with its geometry"
    );
}

#[test]
fn visible_hit_testing_matches_a_full_reverse_scan_at_half_open_edges() {
    let app = tall_app(80);
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
    let width = viewport.width();
    let height = viewport.height();
    for offset in [0, 100, 1000] {
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default().with_scroll_offset(offset),
            &zenui_render::InteractionPaths::default(),
        )
        .expect("scrolled scene");
        let mut points = Vec::new();
        for x in [-5.0, 0.0, 0.5, width / 2.0, width - 0.5, width, width + 5.0] {
            for y in [
                -5.0,
                0.0,
                1.0,
                height / 2.0,
                height - 0.5,
                height,
                height + 5.0,
            ] {
                points.push(Point::new(x, y));
            }
        }
        for element in scene.elements() {
            let rect = element.rect();
            for point in [
                Point::new(rect.x, rect.y),
                Point::new(rect.right() - 0.25, rect.bottom() - 0.25),
                Point::new(rect.right(), rect.y),
                Point::new(rect.x, rect.bottom()),
            ] {
                points.push(point);
            }
        }
        for point in points {
            assert_eq!(
                scene.hit_test(point),
                full_reverse_hit(&scene, point),
                "the visible index must not change the hit at {point:?} (offset {offset})"
            );
        }
    }
}

#[test]
fn the_synthetic_root_gap_is_not_hit_testable() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="height: 900px" />
            <view style="margin-top: 8px; height: 24px" />
        }
    })
    .expect("mount two roots");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(400.0, 300.0, 1.0).expect("viewport");
    let base = Scene::build(&snapshot, viewport).expect("base scene");
    let offset = base.max_scroll_offset();
    assert!(offset > 0);
    let scene = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_scroll_offset(offset),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scrolled scene");

    let first = scene
        .node(snapshot.roots()[0].id().expect("first root"))
        .expect("first root scene")
        .rect();
    let second = scene
        .node(snapshot.roots()[1].id().expect("second root"))
        .expect("second root scene")
        .rect();
    let gap = second.y - first.bottom();
    assert!(
        (gap - 8.0).abs() < 0.01,
        "the explicit margin leaves an 8px gap on the synthetic root"
    );
    let gap_point = Point::new(10.0, first.bottom() + gap / 2.0);
    assert!(
        gap_point.y > 0.0 && gap_point.y < 300.0,
        "the gap is visible at the maximum offset: {gap_point:?}"
    );
    assert_eq!(scene.hit_test(gap_point), None);
}

#[test]
fn a_windowed_list_keeps_its_declared_extent_and_band_geometry() {
    let mut app = Runtime::new();
    let window = open_todo_window(&mut app).expect("open window");
    for index in 0..100 {
        add(&mut app, &format!("row-{index:02}"));
    }
    let snapshot = app.presentation().expect("snapshot");
    let base = build_scene(&snapshot, 800.0);
    let band = base.row_bands()[0];
    assert_eq!(band.total_rows(), 100);
    assert_eq!(band.first_row(), 0);
    assert!((band.row_height() - em(2.5).resolve(16.0)).abs() < 0.001);
    let top = band.top();
    let extent = base.content_extent().height;
    assert!(
        base.elements().len() < 300,
        "only the mounted window is laid out, not 100 rows"
    );
    assert!(snapshot.find_label("Edit row-99").is_none());

    let report = app
        .set_row_window(window, snapshot.row_bands()[0].key(), 40, 10)
        .expect("apply the row window");
    assert!(
        report.is_ok(),
        "applying the row window reports no tree failure: {:?}",
        report.errors()
    );
    assert!(report.changed(), "the requested window differs");
    let snapshot = app.presentation().expect("window snapshot");
    let scene = build_scene(&snapshot, 800.0);
    let band = scene.row_bands()[0];
    assert_eq!(band.first_row(), 40);
    assert_eq!(band.top(), top, "the band anchors at the content top");
    assert!(
        (scene.content_extent().height - extent).abs() < 0.01,
        "the declared extent is independent of the mounted window: {} vs {extent}",
        scene.content_extent().height
    );
    assert!(
        scene.elements().len() < 300,
        "the second window stays bounded"
    );

    let top_spacer = scene
        .node(snapshot.row_bands()[0].top())
        .expect("the top spacer has geometry");
    assert!(
        (top_spacer.rect().height - 40.0 * 40.0).abs() < 0.01,
        "the top spacer covers every row before the window"
    );
    let bottom_spacer = scene
        .elements()
        .iter()
        .rfind(|element| {
            snapshot
                .node(element.id())
                .and_then(|node| node.semantics().role())
                == Some(Role::Spacer)
        })
        .expect("the bottom spacer has geometry");
    assert!(
        (bottom_spacer.rect().height - 50.0 * 40.0).abs() < 0.01,
        "the bottom spacer covers every row after the window"
    );

    assert!(snapshot.find_label("Edit row-40").is_some());
    assert!(
        snapshot.find_label("Edit row-00").is_none(),
        "rows outside the window are not committed"
    );
}

#[test]
fn offscreen_rows_keep_geometry_but_skip_glyphs() {
    let mut app = Runtime::new();
    let window = open_todo_window(&mut app).expect("open window");
    for index in 0..60 {
        add(&mut app, &format!("row-{index:02}"));
    }
    // 默认窗口只挂载前 32 行；显式请求完整窗口后再比较离屏几何。
    let band = app.presentation().expect("snapshot").row_bands()[0].key();
    let report = app
        .set_row_window(window, band, 0, 60)
        .expect("mount every row");
    assert!(
        report.is_ok(),
        "mounting every row reports no tree failure: {:?}",
        report.errors()
    );
    assert!(
        report.changed(),
        "the requested window differs from the default"
    );
    let snapshot = app.presentation().expect("snapshot");
    let short = Scene::build(
        &snapshot,
        Viewport::new(800.0, 300.0, 1.0).expect("short viewport"),
    )
    .expect("short scene");
    let tall = Scene::build(
        &snapshot,
        Viewport::new(800.0, 4000.0, 1.0).expect("tall viewport"),
    )
    .expect("tall scene");
    let id = by_text(&snapshot, "text", "row-59");

    let offscreen = short.node(id).expect("offscreen geometry is kept");
    assert!(offscreen.text().is_empty(), "offscreen glyphs are skipped");
    let visible = tall.node(id).expect("visible element");
    assert!(
        !visible.text().is_empty(),
        "a taller viewport shapes the row"
    );
    assert_eq!(
        offscreen.rect(),
        visible.rect(),
        "culling does not move the element"
    );
}

#[test]
fn text_scale_enlarges_fonts_controls_and_glyph_metrics() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    let snapshot = app.presentation().expect("snapshot");
    let base = build_scaled(&snapshot, 800.0, 100);
    let large = build_scaled(&snapshot, 800.0, 225);
    let id = by_text(&snapshot, "text", "Write tests");
    let base_text = base.node(id).expect("base text");
    let large_text = large.node(id).expect("scaled text");

    assert!((base_text.resolved_style().font_size() - 16.0).abs() < 0.01);
    assert!(
        (large_text.resolved_style().font_size() - 36.0).abs() < 0.01,
        "225% scales the default 16-point text to 36.0"
    );
    assert!(large_text.rect().height > base_text.rect().height);
    let glyph = large_text
        .text()
        .iter()
        .flat_map(|run| run.glyphs())
        .next()
        .expect("a scaled glyph");
    assert!(
        glyph.y >= large_text.rect().y && glyph.y < large_text.rect().bottom(),
        "the glyph baseline stays inside the scaled text: {glyph:?} vs {:?}",
        large_text.rect()
    );

    let button = by_text(&snapshot, "button", "Load sample");
    assert!(
        large.node(button).expect("scaled button").rect().height
            > base.node(button).expect("base button").rect().height,
        "a built-in button grows with its text"
    );
}

#[test]
fn text_scale_moves_caret_and_hit_testing_boundaries() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    app.input("Edit Write tests", "Write tests")
        .expect("seed the editor");
    app.focus("Edit Write tests").expect("focus the editor");
    assert!(app.set_caret("Edit Write tests", 5), "place the caret");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("Edit Write tests").expect("input").id();
    let base = build_scaled(&snapshot, 800.0, 100);
    let large = build_scaled(&snapshot, 800.0, 225);
    let base_caret = base.caret(id).expect("base caret");
    let large_caret = large.caret(id).expect("scaled caret");

    assert!(
        large_caret.x > base_caret.x,
        "the caret moves with scaled glyphs"
    );
    assert!(
        large_caret.height > base_caret.height,
        "the caret grows with the line"
    );
    let editor = large.node(id).expect("scaled editor");
    let point = Point::new(large_caret.x, large_caret.y + large_caret.height / 2.0);
    assert_eq!(
        editor.caret_index(point),
        Some(5),
        "hit-testing follows the scaled caret"
    );
}

#[test]
fn text_scale_grows_row_bands_and_scroll_extent() {
    let mut app = runtime();
    for index in 0..30 {
        add(&mut app, &format!("Task {index}"));
    }
    let snapshot = app.presentation().expect("snapshot");
    let base = build_scaled(&snapshot, 800.0, 100);
    let large = build_scaled(&snapshot, 800.0, 225);
    let base_band = base.row_bands().first().expect("base band");
    let large_band = large.row_bands().first().expect("scaled band");

    assert!(
        large_band.row_height() > base_band.row_height(),
        "the em row height follows the scaled font"
    );
    assert!(
        large.max_scroll_offset() > base.max_scroll_offset(),
        "the scaled content has a larger scroll extent"
    );
    let env = SceneEnv::default()
        .with_text_scale_percent(225)
        .with_scroll_offset(100_000);
    let clamped = Scene::build_with(
        &snapshot,
        viewport(800.0),
        &env,
        &zenui_render::InteractionPaths::default(),
    )
    .expect("clamped scaled scene");
    assert_eq!(
        clamped.scroll_offset(),
        clamped.max_scroll_offset(),
        "the stored offset is re-clamped to the scaled extent"
    );
}

#[test]
fn a_shared_cache_does_not_serve_layouts_from_another_text_scale() {
    let mut app = runtime();
    add(&mut app, "Write tests");
    let snapshot = app.presentation().expect("snapshot");
    let mut cache = SceneCache::new();
    let base = Scene::build_cached(
        &snapshot,
        viewport(800.0),
        &SceneEnv::default(),
        &zenui_render::InteractionPaths::default(),
        &mut cache,
    )
    .expect("base scene");
    let large = Scene::build_cached(
        &snapshot,
        viewport(800.0),
        &SceneEnv::default().with_text_scale_percent(225),
        &zenui_render::InteractionPaths::default(),
        &mut cache,
    )
    .expect("scaled scene");
    let id = by_text(&snapshot, "text", "Write tests");

    assert!(
        large
            .node(id)
            .expect("scaled text")
            .resolved_style()
            .font_size()
            > base
                .node(id)
                .expect("base text")
                .resolved_style()
                .font_size()
    );
}

#[test]
fn cjk_and_emoji_stay_inside_scaled_text() {
    let mut app = runtime();
    add(&mut app, "中文 😀");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scaled(&snapshot, 800.0, 225);
    let id = by_text(&snapshot, "text", "中文 😀");
    let element = scene.node(id).expect("scaled CJK text");
    let glyphs: Vec<_> = element.text().iter().flat_map(|run| run.glyphs()).collect();

    assert!(!glyphs.is_empty(), "CJK and emoji produce glyphs");
    assert!(
        glyphs
            .iter()
            .all(|glyph| glyph.y < element.rect().bottom() + 1.0),
        "every glyph stays inside the scaled text box"
    );
    assert!(
        element.rect().height >= element.resolved_style().font_size(),
        "the text box fits one scaled line"
    );
}

#[test]
fn text_scale_outside_the_supported_range_falls_back_to_100() {
    assert_eq!(SceneEnv::default().text_scale_percent(), 100);
    assert_eq!(
        SceneEnv::default()
            .with_text_scale_percent(99)
            .text_scale_percent(),
        100
    );
    assert_eq!(
        SceneEnv::default()
            .with_text_scale_percent(226)
            .text_scale_percent(),
        100
    );
    assert_eq!(
        SceneEnv::default()
            .with_text_scale_percent(225)
            .text_scale_percent(),
        225
    );
}

#[test]
fn hover_and_press_paths_style_ancestors_and_reach_the_cache_key() {
    #[component]
    fn PathHost() -> MountResult<MountPlan> {
        view! {
            <view aria:label="row" class="bg-surface hover:bg-primary active:bg-muted-pressed">
                <text aria:label="child">"child"</text>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <PathHost /> }).expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let row = snapshot.find_label("row").expect("row").id();
    let child = snapshot.find_label("child").expect("child").id();
    let env = SceneEnv::default();
    let background = |scene: &Scene, node| {
        scene
            .node(node)
            .expect("scene element")
            .resolved_style()
            .background()
    };

    let plain = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &env,
        &InteractionPaths::default(),
    )
    .expect("plain scene");
    assert_eq!(
        background(&plain, row),
        Some(token_color(ColorToken::Surface))
    );
    assert_eq!(plain.cache_key().interaction_generation(), 0);

    let hover_only = InteractionPaths::new(vec![child, row], Vec::new(), Vec::new(), 3);
    let hovered =
        Scene::build_with(&snapshot, viewport(400.0), &env, &hover_only).expect("hover-only scene");
    assert_eq!(
        background(&hovered, row),
        Some(token_color(ColorToken::Primary)),
        "hover: applies to the ancestor in the path"
    );

    let paths = InteractionPaths::new(vec![child, row], vec![child, row], Vec::new(), 7);
    let active = Scene::build_with(&snapshot, viewport(400.0), &env, &paths).expect("hover scene");
    assert_eq!(
        background(&active, row),
        Some(token_color(ColorToken::MutedPressed)),
        "press outranks hover on an ancestor in the path"
    );
    assert!(active.node(child).expect("child").hovered());
    assert!(active.node(child).expect("child").pointer_pressed());
    assert!(
        !active.node(row).expect("row").hovered(),
        "the built-in hover visual stays on the deepest hit"
    );
    assert_eq!(
        active.cache_key().interaction_generation(),
        7,
        "the interaction-path generation reaches the cache key"
    );
    assert_eq!(
        active.cache_key().snapshot_revision(),
        snapshot.revision(),
        "the scene key carries the snapshot revision"
    );
    assert_eq!(
        active.cache_key().env_generation(),
        0,
        "the scene key carries the host env generation"
    );
}

#[test]
fn env_generations_invalidate_the_scene_key_without_changing_geometry() {
    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="stable" class="bg-surface" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let env = SceneEnv::default();
    let paths = InteractionPaths::default();
    let base = Scene::build_with(&snapshot, viewport(400.0), &env, &paths).expect("base scene");
    let node = snapshot.find_label("stable").expect("stable").id();
    let rect = base.node(node).expect("element").rect();

    let inflated = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &env.clone().with_env_generation(3).with_high_contrast(true),
        &paths,
    )
    .expect("env scene");
    assert_eq!(
        inflated.cache_key().env_generation(),
        3,
        "env generation reaches the key"
    );
    assert_eq!(
        inflated.cache_key().snapshot_revision(),
        base.cache_key().snapshot_revision(),
        "a high-contrast/env change does not touch the snapshot revision"
    );
    assert_eq!(
        inflated.node(node).expect("element").rect(),
        rect,
        "high contrast and env generation do not relayout"
    );

    let repathed = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &env,
        &paths.clone().with_generation(9),
    )
    .expect("repathed scene");
    assert_eq!(repathed.cache_key().interaction_generation(), 9);
    assert_ne!(
        repathed.cache_key(),
        base.cache_key(),
        "path generation alone changes the cache key"
    );
}

#[test]
fn class_tokens_resolve_through_the_scene_theme() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! { <view aria:label="themed" class="bg-primary p-2 rounded-md" /> }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("themed").expect("themed").id();
    let paths = InteractionPaths::default();
    let light = Scene::build_with(&snapshot, viewport(400.0), &SceneEnv::default(), &paths)
        .expect("light scene");
    let dark = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(Theme::dark()),
        &paths,
    )
    .expect("dark scene");

    let light_style = light.node(id).expect("light element").resolved_style();
    let dark_style = dark.node(id).expect("dark element").resolved_style();
    assert_eq!(
        light_style.background(),
        Some(token_color(ColorToken::Primary))
    );
    assert_eq!(
        dark_style.background(),
        Some(dark_token_color(ColorToken::Primary)),
        "the same class resolves through the dark theme"
    );
    assert_eq!(light_style.radius(), 8.0);
    assert_eq!(dark_style.radius(), 8.0, "non-color tokens stay identical");
    assert_eq!(
        light.node(id).expect("light").rect(),
        dark.node(id).expect("dark").rect(),
        "a color-only theme switch does not change geometry"
    );
}

#[test]
fn inline_color_tokens_resolve_through_the_scene_theme() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="inline-token"
                style:background={once(Color::Token(ColorToken::Primary))}
                style:color={once(Color::Token(ColorToken::MutedForeground))}
            />
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot
        .find_label("inline-token")
        .expect("inline-token")
        .id();
    let paths = InteractionPaths::default();
    let light = Scene::build_with(&snapshot, viewport(400.0), &SceneEnv::default(), &paths)
        .expect("light scene");
    let dark = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(Theme::dark()),
        &paths,
    )
    .expect("dark scene");
    let light_style = light.node(id).expect("light element").resolved_style();
    let dark_style = dark.node(id).expect("dark element").resolved_style();
    assert_eq!(
        light_style.background(),
        Some(token_color(ColorToken::Primary)),
        "an inline token uses the light theme"
    );
    assert_eq!(
        dark_style.background(),
        Some(dark_token_color(ColorToken::Primary)),
        "the same inline token follows the dark theme"
    );
    assert_eq!(
        light_style.text_color(),
        Some(token_color(ColorToken::MutedForeground))
    );
    assert_eq!(
        dark_style.text_color(),
        Some(dark_token_color(ColorToken::MutedForeground))
    );
}

#[test]
fn an_inline_token_missing_from_the_theme_is_an_explicit_error() {
    const STYLE: &[StyleDeclaration] = &[StyleDeclaration::inline(
        Property::Background,
        StyleValue::Color(Color::Token(ColorToken::Success)),
    )];
    // 调色板需要的颜色 token 全部提供，只缺 inline 引用的 success。
    let mut theme = Theme::empty();
    for descriptor in ColorToken::tokens() {
        if descriptor.id() == TokenId::Color(ColorToken::Success) {
            continue;
        }
        theme
            .set(descriptor.id(), TokenValue::Color([1, 2, 3, 255]))
            .expect("a color value fits a color token");
    }
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::styled_element(
            "view",
            Vec::new(),
            STYLE,
            Vec::new(),
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let node = snapshot.roots()[0].id().expect("root element");
    match Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(theme),
        &InteractionPaths::default(),
    ) {
        Err(SceneError::MissingStyleToken {
            node: failed,
            token,
        }) => {
            assert_eq!(failed, node);
            assert_eq!(token, TokenId::Color(ColorToken::Success));
        }
        other => panic!("expected MissingStyleToken, got {other:?}"),
    }
}

#[test]
fn the_scene_palette_derives_from_the_environment_theme() {
    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="plain" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let paths = InteractionPaths::default();
    let light = Scene::build_with(&snapshot, viewport(400.0), &SceneEnv::default(), &paths)
        .expect("light scene");
    let dark_env = SceneEnv::default().with_theme(Theme::dark());
    let dark =
        Scene::build_with(&snapshot, viewport(400.0), &dark_env, &paths).expect("dark scene");
    assert_eq!(
        light.palette(),
        zenui_render::RenderPalette::from_theme(&Theme::light()).expect("complete light theme")
    );
    assert_eq!(
        dark.palette(),
        zenui_render::RenderPalette::from_theme(&Theme::dark()).expect("complete dark theme")
    );
    assert_ne!(
        light.palette().background,
        dark.palette().background,
        "the theme reaches paint through the scene"
    );
    assert_eq!(
        dark_env.theme().mode(),
        zenui_style::theme::ThemeMode::Dark,
        "building a scene does not mutate the environment theme"
    );
    let plain = snapshot.find_label("plain").expect("plain").id();
    assert_eq!(
        light.node(plain).expect("light").rect(),
        dark.node(plain).expect("dark").rect(),
        "a color-only theme switch keeps geometry identical"
    );
}

#[test]
fn an_incomplete_theme_is_a_missing_theme_token_error() {
    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="plain" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    match Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(Theme::empty()),
        &InteractionPaths::default(),
    ) {
        Err(SceneError::MissingThemeToken { token }) => assert_eq!(
            token,
            TokenId::Color(ColorToken::Background),
            "the palette reports its first missing color token"
        ),
        other => panic!("expected MissingThemeToken, got {other:?}"),
    }
}

#[test]
fn the_scene_cache_re_resolves_class_tokens_when_the_theme_changes() {
    let mut app = Runtime::new();
    app.mount(|| view! { <view aria:label="themed" class="bg-primary" /> })
        .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("themed").expect("themed").id();
    let paths = InteractionPaths::default();
    let mut cache = SceneCache::new();
    let light = Scene::build_cached(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default(),
        &paths,
        &mut cache,
    )
    .expect("light scene");
    let dark = Scene::build_cached(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(Theme::dark()),
        &paths,
        &mut cache,
    )
    .expect("dark scene");
    assert_eq!(
        light
            .node(id)
            .expect("light element")
            .resolved_style()
            .background(),
        Some(token_color(ColorToken::Primary))
    );
    assert_eq!(
        dark.node(id)
            .expect("dark element")
            .resolved_style()
            .background(),
        Some(dark_token_color(ColorToken::Primary)),
        "the retained path re-resolves the color token"
    );
    assert_eq!(
        dark.layout_stats().nodes_recomputed(),
        0,
        "a color-only theme switch does not relayout"
    );
}

#[test]
fn a_custom_theme_override_changes_token_geometry() {
    let mut theme = Theme::light();
    theme
        .set(
            TokenId::Spacing(SpacingToken::Step2),
            TokenValue::Spacing(24),
        )
        .expect("a spacing value fits a spacing token");
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-row">
                <view aria:label="padded" class="p-2" />
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("padded").expect("padded").id();
    let paths = InteractionPaths::default();
    let default_scene = Scene::build_with(&snapshot, viewport(400.0), &SceneEnv::default(), &paths)
        .expect("default scene");
    let themed_scene = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(theme),
        &paths,
    )
    .expect("themed scene");
    let default_rect = default_scene.node(id).expect("default").rect();
    let themed_rect = themed_scene.node(id).expect("themed").rect();
    assert_eq!(default_rect.width, 16.0, "p-2 is two 8-point steps");
    assert_eq!(
        themed_rect.width, 48.0,
        "the same class follows the overridden space.2 token"
    );
}

#[test]
fn a_missing_style_token_is_an_explicit_scene_error() {
    const STYLE: &[StyleDeclaration] = &[StyleDeclaration::new(
        Property::Background,
        StyleValue::Token(TokenId::Color(ColorToken::Success)),
        Condition::BASE,
    )];
    // 调色板需要的颜色 token 全部提供，只缺 class 引用的 success；场景因此
    // 能先派生调色板，再在样式解析处报告缺失的声明 token。
    let mut theme = Theme::empty();
    for descriptor in ColorToken::tokens() {
        if descriptor.id() == TokenId::Color(ColorToken::Success) {
            continue;
        }
        theme
            .set(descriptor.id(), TokenValue::Color([1, 2, 3, 255]))
            .expect("a color value fits a color token");
    }
    let mut app = Runtime::new();
    app.open_window("main", |_| {
        Ok(MountPlan::new(vec![zenui::view::styled_element(
            "view",
            Vec::new(),
            STYLE,
            Vec::new(),
            Vec::new(),
        )]))
    })
    .expect("window");
    let snapshot = app.presentation().expect("snapshot");
    let node = snapshot.roots()[0].id().expect("root element");
    match Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_theme(theme),
        &InteractionPaths::default(),
    ) {
        Err(SceneError::MissingStyleToken {
            node: failed,
            token,
        }) => {
            assert_eq!(failed, node);
            assert_eq!(token, TokenId::Color(ColorToken::Success));
        }
        other => panic!("expected MissingStyleToken, got {other:?}"),
    }
}

#[test]
fn the_extended_conditions_read_committed_state_and_the_environment() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button aria:label="selected" selected={true} class="bg-muted data-selected:bg-primary" />
                <button aria:label="open" expanded={true} class="bg-muted data-open:bg-destructive" />
                <button aria:label="highlighted" highlighted={true} class="bg-muted data-highlighted:bg-primary" />
                <button aria:label="invalid" invalid={true} class="bg-muted data-invalid:bg-destructive" />
                <checkbox aria:label="indeterminate" indeterminate={true} class="bg-muted indeterminate:bg-primary" />
                <text-input aria:label="readonly" read-only={true} class="bg-muted read-only:bg-primary" />
                <text-input aria:label="placeholder" class="bg-muted placeholder-shown:bg-destructive" />
                <text-input aria:label="filled" value="text" class="bg-muted placeholder-shown:bg-destructive" />
                <view aria:label="drop" class="bg-muted data-drag-over:bg-primary" />
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let paths = InteractionPaths::default();
    let drop = snapshot.find_label("drop").expect("drop target").id();
    let scene = Scene::build_with(
        &snapshot,
        viewport(400.0),
        &SceneEnv::default().with_drag_over(Some(drop)),
        &paths,
    )
    .expect("scene");

    for (label, token) in [
        ("selected", ColorToken::Primary),
        ("open", ColorToken::Destructive),
        ("highlighted", ColorToken::Primary),
        ("invalid", ColorToken::Destructive),
        ("indeterminate", ColorToken::Primary),
        ("readonly", ColorToken::Primary),
        ("placeholder", ColorToken::Destructive),
        ("drop", ColorToken::Primary),
    ] {
        assert_eq!(
            background_by_label(&snapshot, &scene, label),
            Some(token_color(token)),
            "{label}: selects its declaration"
        );
    }
    assert_eq!(
        background_by_label(&snapshot, &scene, "filled"),
        Some(token_color(ColorToken::Muted)),
        "placeholder: only applies while the committed value is empty"
    );
}

#[test]
fn extended_condition_ranks_break_ties() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <button
                    aria:label="invalid-wins"
                    invalid={true}
                    selected={true}
                    class="data-selected:bg-primary data-invalid:bg-destructive"
                >"Invalid"</button>
                <button
                    aria:label="open-wins"
                    selected={true}
                    expanded={true}
                    class="data-selected:bg-primary data-open:bg-destructive"
                >"Open"</button>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    assert_eq!(
        background_by_label(&snapshot, &scene, "invalid-wins"),
        Some(token_color(ColorToken::Destructive)),
        "invalid outranks selected"
    );
    assert_eq!(
        background_by_label(&snapshot, &scene, "open-wins"),
        Some(token_color(ColorToken::Destructive)),
        "open outranks selected"
    );
}

#[test]
fn per_side_box_properties_and_alignment_reach_layout() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <view class="flex flex-row">
                    <view aria:label="sides" class="self-start pt-4 pr-2 pb-1 pl-3" />
                </view>
                <view aria:label="self-row" class="flex flex-row" style:height={once(px(100.0))}>
                    <view aria:label="bottom" class="self-end p-1" />
                </view>
                <view class="flex flex-row">
                    <view aria:label="bounded" class="w-full max-w-10" />
                </view>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let rect = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
            .rect()
    };
    let sides = rect("sides");
    assert_eq!(sides.width, 20.0, "pl-3 + pr-2 makes a 20-point box");
    assert_eq!(sides.height, 20.0, "pt-4 + pb-1 makes a 20-point box");
    let row = rect("self-row");
    let bottom = rect("bottom");
    assert_eq!(row.height, 100.0);
    assert!(
        (bottom.y + bottom.height - (row.y + row.height)).abs() < 0.5,
        "self-end pins the child to the cross-axis end: {bottom:?} in {row:?}"
    );
    assert_eq!(
        rect("bounded").width,
        40.0,
        "max-w-10 clamps the full-width child"
    );
}

#[test]
fn text_alignment_and_line_height_reach_the_text_stack() {
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <text aria:label="left" style:width={once(px(200.0))}>"ab"</text>
                <text aria:label="center" style:width={once(px(200.0))} class="text-center">"ab"</text>
                <text aria:label="right" style:width={once(px(200.0))} class="text-right">"ab"</text>
                <text aria:label="tight" style:width={once(px(60.0))} class="leading-tight">"one two three"</text>
                <text aria:label="loose" style:width={once(px(60.0))} class="leading-loose">"one two three"</text>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = build_scene(&snapshot, 400.0);
    let first_glyph_x = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
            .text()
            .iter()
            .flat_map(|run| run.glyphs())
            .next()
            .expect("a shaped glyph")
            .x
    };
    let left = first_glyph_x("left");
    let center = first_glyph_x("center");
    let right = first_glyph_x("right");
    assert!(left < center, "text-center shifts the line right");
    assert!(center < right, "text-right shifts further");
    let height = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
            .rect()
            .height
    };
    assert!(
        height("loose") > height("tight"),
        "leading-loose grows the line box: tight={} loose={}",
        height("tight"),
        height("loose")
    );
}
