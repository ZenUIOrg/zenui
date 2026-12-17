//! 验收：截断、行数限制、装饰线、字距与断行规则在场景几何中的一致性。
//!
//! 每个用例用封闭 class 词表构造手工快照，断言文本 run、场景装饰、caret 与
//! 辅助功能文本范围读取同一份显示映射：截断只隐藏源文本后缀，省略号不是
//! 源文本字符；caret、selection 与 UIA 偏移不因截断而移动。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::{parse_class_literal, px};
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotSemantics, SnapshotText,
    SnapshotValue, TextEditState,
};
use zenui_render::{
    DecorationKind, Direction, InteractionPaths, Point, Scene, SceneEnv, Viewport, accessibility,
};

const LONG_LATIN: &str = "the quick brown fox jumps over the lazy dog";
const LONG_WORD: &str = "antidisestablishmentarianism";
const HEBREW: &str = "שלום עולם שלום עולם";

fn viewport(width: f32, height: f32) -> Viewport {
    Viewport::new(width, height, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(text).unwrap_or_else(|errors| panic!("{text:?}: {errors:?}"))
}

fn width(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Width, StyleValue::Length(px(value)))
}

fn element(
    slot: u32,
    tag: &'static str,
    class: &'static str,
    mut inline: Vec<StyleDeclaration>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
    let mut styles = classes(class);
    styles.append(&mut inline);
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        tag,
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        SnapshotSemantics::default(),
        children,
    ))
}

fn text_element(
    slot: u32,
    text_slot: u32,
    class: &'static str,
    inline: Vec<StyleDeclaration>,
    value: &str,
) -> SnapshotNode {
    element(
        slot,
        "text",
        class,
        inline,
        vec![SnapshotNode::Text(SnapshotText::new(
            node(text_slot).presentation_key(),
            value.to_owned(),
        ))],
    )
}

fn input_element(
    slot: u32,
    class: &'static str,
    inline: Vec<StyleDeclaration>,
    value: &str,
    caret: usize,
    selection: Option<(usize, usize)>,
) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "text-input",
        vec![SnapshotAttr::new(
            "value",
            SnapshotValue::Text(value.to_owned()),
        )],
        StyleList::from_vec({
            let mut styles = classes(class);
            styles.extend(inline);
            styles
        }),
        Some(TextEditState::new(
            caret,
            selection.map_or(caret, |(start, _)| start),
            selection,
            None,
            None,
        )),
        SnapshotSemantics::default().with_label("editor"),
        Vec::new(),
    ))
}

fn snapshot(revision: u64, roots: Vec<SnapshotNode>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, None, Appearance::Light, Vec::new(), revision)
}

fn focused_snapshot(
    revision: u64,
    focus: NodeId,
    roots: Vec<SnapshotNode>,
) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, Some(focus), Appearance::Light, Vec::new(), revision)
}

fn build(snapshot: &PresentationSnapshot, viewport: Viewport) -> Scene {
    Scene::build(snapshot, viewport).expect("scene")
}

fn build_directed(snapshot: &PresentationSnapshot, direction: Direction) -> Scene {
    Scene::build_with(
        snapshot,
        viewport(400.0, 300.0),
        &SceneEnv::default().with_direction(direction),
        &InteractionPaths::default(),
    )
    .expect("directed scene")
}

fn scene_element(scene: &Scene, slot: u32) -> &zenui_render::SceneElement {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
}

fn glyphs(scene: &Scene, slot: u32) -> Vec<zenui_render::PositionedGlyph> {
    scene_element(scene, slot)
        .text()
        .iter()
        .flat_map(|run| run.glyphs())
        .copied()
        .collect()
}

fn baselines(scene: &Scene, slot: u32) -> Vec<f32> {
    let mut values: Vec<f32> = scene_element(scene, slot)
        .text()
        .iter()
        .map(|run| run.baseline())
        .collect();
    values.sort_by(f32::total_cmp);
    values.dedup_by(|left, right| (*left - *right).abs() < 0.01);
    values
}

#[test]
fn single_line_truncation_fits_glyphs_inside_the_box() {
    let node = text_element(1, 2, "truncate", vec![width(90.0)], LONG_LATIN);
    let scene = build(&snapshot(1, vec![node]), viewport(400.0, 300.0));
    let rect = scene_element(&scene, 1).rect();
    assert_eq!(rect.width, 90.0, "the inline width wins");
    let glyphs = glyphs(&scene, 1);
    assert!(!glyphs.is_empty());
    assert_eq!(
        baselines(&scene, 1).len(),
        1,
        "truncate keeps a single line"
    );
    for glyph in &glyphs {
        assert!(
            glyph.x >= rect.x - 0.5 && glyph.x + glyph.advance <= rect.right() + 0.5,
            "glyph {glyph:?} stays inside {rect:?}"
        );
    }
    // 截断改变了可见文本：最后一个字形不再对应整段源文本的宽度。
    let used = glyphs.iter().map(|glyph| glyph.advance).sum::<f32>();
    assert!(used <= rect.width + 0.5);
    assert!(
        scene_element(&scene, 1).text().len() <= 2,
        "one line is emitted as a single run"
    );
}

#[test]
fn line_clamp_limits_visible_baselines_to_the_declared_count() {
    let mut scene_heights = Vec::new();
    for lines in [1_u16, 2, 3] {
        let node = text_element(
            1,
            2,
            "",
            vec![
                StyleDeclaration::new(
                    Property::LineClamp,
                    StyleValue::LineClamp(lines),
                    Condition::BASE,
                ),
                width(120.0),
            ],
            LONG_LATIN,
        );
        let scene = build(&snapshot(1, vec![node]), viewport(400.0, 300.0));
        let rect = scene_element(&scene, 1).rect();
        let line_positions = baselines(&scene, 1);
        assert!(
            line_positions.len() <= usize::from(lines),
            "line-clamp-{lines} shows at most {lines} lines, got {}",
            line_positions.len()
        );
        assert_eq!(
            line_positions.len(),
            usize::from(lines),
            "the fixture fills the clamp"
        );
        for glyph in glyphs(&scene, 1) {
            assert!(glyph.x + glyph.advance <= rect.right() + 0.5);
        }
        scene_heights.push(
            line_positions.last().copied().expect("baseline")
                - line_positions.first().copied().expect("baseline"),
        );
    }
    assert!(
        scene_heights[0] < scene_heights[1] && scene_heights[1] < scene_heights[2],
        "more lines span more vertical space: {scene_heights:?}"
    );
}

#[test]
fn truncation_uses_the_environment_direction_and_stays_inside_the_box() {
    let node = text_element(1, 2, "truncate text-end", vec![width(80.0)], HEBREW);
    let snapshot = snapshot(1, vec![node]);
    for direction in [Direction::Ltr, Direction::Rtl] {
        let scene = build_directed(&snapshot, direction);
        let rect = scene_element(&scene, 1).rect();
        let glyphs = glyphs(&scene, 1);
        assert!(!glyphs.is_empty(), "RTL text shapes glyphs");
        assert_eq!(baselines(&scene, 1).len(), 1);
        for glyph in &glyphs {
            assert!(
                glyph.x >= rect.x - 0.5 && glyph.x + glyph.advance <= rect.right() + 0.5,
                "direction {direction:?}: glyph {glyph:?} stays inside {rect:?}"
            );
        }
    }
}

#[test]
fn underline_and_strikethrough_emit_scene_decorations_on_the_text_lines() {
    let underline = text_element(1, 2, "underline", Vec::new(), "underlined");
    let strike = text_element(3, 4, "line-through", Vec::new(), "struck");
    let scene = build(
        &snapshot(1, vec![underline, strike]),
        viewport(400.0, 300.0),
    );
    let underline_rect = scene_element(&scene, 1).rect();
    let strike_rect = scene_element(&scene, 3).rect();

    let by_node = |slot: u32| -> Vec<_> {
        scene
            .decorations()
            .iter()
            .filter(|decoration| decoration.node() == node(slot))
            .collect()
    };
    let underline_decorations = by_node(1);
    let strike_decorations = by_node(3);
    assert_eq!(underline_decorations.len(), 1);
    assert_eq!(strike_decorations.len(), 1);
    assert_eq!(underline_decorations[0].kind(), DecorationKind::Underline);
    assert_eq!(strike_decorations[0].kind(), DecorationKind::Strikethrough);

    let underline_baseline = scene_element(&scene, 1)
        .text()
        .first()
        .expect("a run")
        .baseline();
    let strike_baseline = scene_element(&scene, 3)
        .text()
        .first()
        .expect("a run")
        .baseline();
    let underline = underline_decorations[0].rect();
    let strike = strike_decorations[0].rect();
    assert!(underline.x >= underline_rect.x - 0.5);
    assert!(underline.right() <= underline_rect.right() + 0.5);
    assert!(
        underline.y >= underline_baseline,
        "underline sits below the baseline"
    );
    assert!(
        strike.y < strike_baseline,
        "strikethrough crosses above the baseline"
    );
    assert!(
        strike.y - strike_rect.y < underline.y - underline_rect.y,
        "strikethrough is above the underline within its own box"
    );
    assert!(underline.height >= 1.0 && strike.height >= 1.0);
    assert!(underline_rect.contains(Point::new(underline.x + 1.0, underline.y)));
    assert!(strike_rect.contains(Point::new(strike.x + 1.0, strike.y)));
}

#[test]
fn hover_underline_changes_paint_only() {
    let text = text_element(1, 2, "hover:underline", Vec::new(), "hover me");
    let snapshot = snapshot(1, vec![text]);
    let idle = build(&snapshot, viewport(400.0, 300.0));
    let hovered = Scene::build_with(
        &snapshot,
        viewport(400.0, 300.0),
        &SceneEnv::default().with_hovered(Some(node(1))),
        &InteractionPaths::new(Vec::<NodeId>::new(), vec![node(1)], Vec::<NodeId>::new(), 1),
    )
    .expect("hovered scene");
    let underline = |scene: &Scene| {
        scene
            .decorations()
            .iter()
            .filter(|decoration| {
                decoration.node() == node(1) && decoration.kind() == DecorationKind::Underline
            })
            .count()
    };
    assert_eq!(underline(&idle), 0, "hover styles are inactive by default");
    assert_eq!(underline(&hovered), 1, "hover adds only decoration paint");
    let idle_element = scene_element(&idle, 1);
    let hovered_element = scene_element(&hovered, 1);
    assert_eq!(idle_element.rect(), hovered_element.rect());
    // 独立的 SceneCache 会带来不同的字体 blob 身份；比较字形本身而不是 run 句柄。
    let placed = |scene: &Scene| -> Vec<(u32, f32, f32, f32)> {
        glyphs(scene, 1)
            .into_iter()
            .map(|glyph| (glyph.id, glyph.x, glyph.y, glyph.advance))
            .collect()
    };
    assert_eq!(
        placed(&idle),
        placed(&hovered),
        "glyph positions and ids are identical"
    );
}

#[test]
fn a_cached_scene_refreshes_hover_decoration_without_moving_geometry() {
    let text = text_element(1, 2, "hover:underline", Vec::new(), "hover me");
    let snapshot = snapshot(1, vec![text]);
    let mut cache = zenui_render::SceneCache::new();
    let viewport = viewport(400.0, 300.0);
    let idle = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("idle scene");
    let hovered = Scene::build_cached(
        &snapshot,
        viewport,
        &SceneEnv::default().with_hovered(Some(node(1))),
        &InteractionPaths::new(Vec::<NodeId>::new(), vec![node(1)], Vec::<NodeId>::new(), 1),
        &mut cache,
    )
    .expect("hovered scene");
    assert_eq!(idle.layout_stats().full_rebuilds(), 1);
    assert_eq!(
        hovered.layout_stats().full_rebuilds(),
        0,
        "the snapshot is unchanged; only styles are re-resolved"
    );
    assert_eq!(
        idle.node(node(1)).expect("text").rect(),
        hovered.node(node(1)).expect("text").rect()
    );
    let decorations = |scene: &Scene| {
        scene
            .decorations()
            .iter()
            .filter(|decoration| {
                decoration.node() == node(1) && decoration.kind() == DecorationKind::Underline
            })
            .count()
    };
    assert_eq!(decorations(&idle), 0);
    assert_eq!(decorations(&hovered), 1);
}

#[test]
fn letter_spacing_changes_the_measured_line_and_its_glyphs() {
    let plain = text_element(1, 2, "", vec![width(400.0)], "spacing");
    let wide = text_element(3, 4, "tracking-wide", vec![width(400.0)], "spacing");
    let scene = build(&snapshot(1, vec![plain, wide]), viewport(400.0, 300.0));
    let last_right = |slot: u32| {
        glyphs(&scene, slot)
            .iter()
            .map(|glyph| glyph.x + glyph.advance)
            .fold(f32::MIN, f32::max)
    };
    assert!(
        last_right(3) > last_right(1),
        "positive tracking widens the line"
    );
    let first = |slot: u32| glyphs(&scene, slot).first().copied().expect("glyph");
    assert!(
        (first(3).x - first(1).x).abs() < 0.01,
        "tracking does not move the line start"
    );
}

#[test]
fn word_break_modes_change_scene_line_count_for_long_words() {
    let normal = text_element(1, 2, "", vec![width(50.0)], LONG_WORD);
    let broken = text_element(3, 4, "break-all", vec![width(50.0)], LONG_WORD);
    let scene = build(&snapshot(1, vec![normal, broken]), viewport(400.0, 300.0));
    assert_eq!(
        baselines(&scene, 1).len(),
        1,
        "a long word overflows instead of breaking by default"
    );
    assert!(
        baselines(&scene, 3).len() > 1,
        "break-all splits the long word"
    );
    for glyph in glyphs(&scene, 3) {
        assert!(glyph.x + glyph.advance <= 50.0 + 0.5);
    }
}

#[test]
fn caret_selection_and_uia_ranges_share_one_truncated_display_mapping() {
    let value = LONG_LATIN;
    let characters = value.chars().count();
    let input = input_element(
        1,
        "truncate",
        vec![width(110.0)],
        value,
        characters,
        Some((0, characters)),
    );
    let snapshot = focused_snapshot(1, node(1), vec![input]);
    let scene = build(&snapshot, viewport(400.0, 300.0));
    let element = scene_element(&scene, 1);
    let rect = element.rect();
    let caret = scene.caret(node(1)).expect("a focused caret");
    assert!(
        caret.x >= rect.x - 0.5 && caret.right() <= rect.right() + 0.5,
        "the caret stays inside the input: {caret:?} vs {rect:?}"
    );
    assert_eq!(
        element.caret_at_value(characters),
        Some(caret),
        "the value-end caret is the visible truncation boundary"
    );

    // 点击 caret 位置映射到可见前缀边界，而不是被隐藏的源文本偏移。
    let point = Point::new(caret.x, caret.y + caret.height / 2.0);
    let index = element.caret_index(point).expect("a caret index");
    assert!(
        index < characters,
        "the click does not jump past the ellipsis"
    );
    assert_eq!(
        element.caret_at_value(index),
        Some(caret),
        "the mapped index reads back the same caret geometry"
    );

    let selection_rects: Vec<_> = scene
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == node(1) && decoration.kind() == DecorationKind::Selection
        })
        .map(|decoration| decoration.rect())
        .collect();
    assert!(
        !selection_rects.is_empty(),
        "the visible selection is painted"
    );
    assert!(
        selection_rects
            .iter()
            .all(|selection| selection.right() <= rect.right() + 0.5),
        "selection geometry is clipped to the visible text"
    );

    // UIA 的文档偏移仍是完整已提交值；截断只影响几何，不移动 range。
    let accessibility = accessibility::build(&snapshot, &scene, "title", true);
    let accessible = accessibility.node(node(1)).expect("the editor node");
    assert_eq!(accessible.value(), Some(value));
    let geometry = accessible.text_geometry().expect("text geometry");
    assert_eq!(geometry.caret(), characters, "UIA caret is a value offset");
    assert_eq!(geometry.caret_rect(), Some(caret));
    assert_eq!(geometry.selection(), Some((0, characters)));
    assert!(
        geometry
            .selection_rects()
            .iter()
            .all(|selection| selection.right() <= rect.right() + 0.5),
        "UIA selection rectangles use the same clipped geometry"
    );
}

fn access_element(slot: u32, text_slot: u32, key: &str, value: &str) -> SnapshotNode {
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "button",
        vec![SnapshotAttr::new(
            "access-key",
            SnapshotValue::Text(key.to_owned()),
        )],
        StyleList::from_vec(classes("")),
        None,
        SnapshotSemantics::default().with_label(value),
        vec![SnapshotNode::Text(SnapshotText::new(
            node(text_slot).presentation_key(),
            value.to_owned(),
        ))],
    ))
}

fn build_with_env(snapshot: &PresentationSnapshot, env: &SceneEnv) -> Scene {
    Scene::build_with(
        snapshot,
        viewport(400.0, 300.0),
        env,
        &InteractionPaths::default(),
    )
    .expect("scene")
}

fn access_decorations(scene: &Scene, slot: u32) -> Vec<zenui_render::Decoration> {
    scene
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == node(slot) && decoration.kind() == DecorationKind::AccessKey
        })
        .copied()
        .collect()
}

#[test]
fn access_key_underline_appears_only_while_mnemonics_are_visible() {
    let snapshot = snapshot(1, vec![access_element(1, 2, "s", "Save")]);

    let hidden = build_with_env(&snapshot, &SceneEnv::default());
    assert!(
        access_decorations(&hidden, 1).is_empty(),
        "no mnemonic underline without the host transient"
    );

    let visible = build_with_env(
        &snapshot,
        &SceneEnv::default().with_access_keys_visible(true),
    );
    let decorations = access_decorations(&visible, 1);
    assert_eq!(decorations.len(), 1, "one underline for the first match");
    let underline = decorations[0].rect();
    let rect = scene_element(&visible, 1).rect();
    assert!(underline.width > 0.0 && underline.height >= 1.0);
    assert!(
        underline.x >= rect.x - 0.5 && underline.right() <= rect.right() + 0.5,
        "the underline stays inside the text box"
    );

    // 同一个字符的首个字形与下划线共享起点；下划线只覆盖该字符。
    let first = glyphs(&visible, 1).first().copied().expect("a glyph");
    assert!((underline.x - first.x).abs() < 0.5);
    assert!((underline.width - first.advance).abs() < 0.5);
}

#[test]
fn access_key_underline_matches_ascii_case_insensitively() {
    let snapshot = snapshot(1, vec![access_element(1, 2, "V", "value")]);
    let scene = build_with_env(
        &snapshot,
        &SceneEnv::default().with_access_keys_visible(true),
    );
    let underline = access_decorations(&scene, 1)[0].rect();
    let first = glyphs(&scene, 1).first().copied().expect("a glyph");
    assert!((underline.x - first.x).abs() < 0.5);
    assert!((underline.width - first.advance).abs() < 0.5);
}

#[test]
fn access_key_underline_requires_a_visible_single_character() {
    let missing = snapshot(1, vec![access_element(1, 2, "z", "Save")]);
    let scene = build_with_env(
        &missing,
        &SceneEnv::default().with_access_keys_visible(true),
    );
    assert!(
        access_decorations(&scene, 1).is_empty(),
        "a character absent from the text has no underline"
    );

    let invalid = snapshot(2, vec![access_element(1, 2, "save", "Save")]);
    let scene = build_with_env(
        &invalid,
        &SceneEnv::default().with_access_keys_visible(true),
    );
    assert!(
        access_decorations(&scene, 1).is_empty(),
        "multi-character access keys are not mnemonics"
    );

    let label_only = SnapshotNode::Element(SnapshotElement::new(
        node(1),
        "button",
        vec![SnapshotAttr::new(
            "access-key",
            SnapshotValue::Text(String::from("l")),
        )],
        StyleList::from_vec(classes("")),
        None,
        SnapshotSemantics::default().with_label("label without text"),
        Vec::new(),
    ));
    let scene = build_with_env(
        &snapshot(3, vec![label_only]),
        &SceneEnv::default().with_access_keys_visible(true),
    );
    assert!(
        access_decorations(&scene, 1).is_empty(),
        "a label attribute has no visual text to underline"
    );
}

#[test]
fn access_key_underline_survives_rtl_layout() {
    let snapshot = snapshot(1, vec![access_element(1, 2, "s", "Save")]);
    let scene = build_with_env(
        &snapshot,
        &SceneEnv::default()
            .with_direction(Direction::Rtl)
            .with_access_keys_visible(true),
    );
    let underline = access_decorations(&scene, 1);
    assert_eq!(underline.len(), 1);
    assert!(underline[0].rect().width > 0.0);
}

#[test]
fn resizing_reclamps_text_without_moving_caret_or_uia_offsets() {
    let value = LONG_LATIN;
    let characters = value.chars().count();
    let input = input_element(1, "line-clamp-2", Vec::new(), value, characters, None);
    let snapshot = focused_snapshot(1, node(1), vec![input]);
    let mut heights = Vec::new();
    for viewport_width in [200.0, 100.0] {
        let scene = build(&snapshot, viewport(viewport_width, 300.0));
        let rect = scene_element(&scene, 1).rect();
        let caret = scene.caret(node(1)).expect("caret");
        assert!(caret.right() <= rect.right() + 0.5);
        assert!(
            baselines(&scene, 1).len() <= 2,
            "the clamp survives the resize"
        );
        heights.push(rect.height);
        let accessibility = accessibility::build(&snapshot, &scene, "title", true);
        let accessible = accessibility.node(node(1)).expect("editor");
        assert_eq!(
            accessible.text_geometry().expect("geometry").caret(),
            characters
        );
    }
    assert!(
        heights[1] <= heights[0],
        "the narrower input never grows past the clamp: {heights:?}"
    );
}
