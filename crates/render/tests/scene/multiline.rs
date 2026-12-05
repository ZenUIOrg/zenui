//! 多行编辑器场景：内部滚动、caret 显露、行导航、占位符与密码掩码。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::parse_class_literal;
use zenui_presentation::{
    Appearance, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode,
    SnapshotSemantics, SnapshotValue, TextEditState,
};
use zenui_render::accessibility;
use zenui_render::{
    CaretMotion, InteractionPaths, Point as ScenePoint, Scene, SceneEnv, ScrollOffset, Viewport,
};

fn viewport() -> Viewport {
    Viewport::new(600.0, 400.0, 1.0).expect("viewport")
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

/// 一个 `text-input` 叶子；属性按数据键顺序给出。
struct Input {
    attrs: Vec<(&'static str, SnapshotValue)>,
    styles: Vec<StyleDeclaration>,
    value: &'static str,
    caret: usize,
    selection: Option<(usize, usize)>,
    preedit: Option<&'static str>,
    composition: Option<(usize, usize)>,
    focused: bool,
}

impl Input {
    fn new(value: &'static str) -> Self {
        Self {
            attrs: Vec::new(),
            styles: Vec::new(),
            value,
            caret: 0,
            selection: None,
            preedit: None,
            composition: None,
            focused: false,
        }
    }

    fn composing(mut self, preedit: &'static str, composition: (usize, usize)) -> Self {
        self.preedit = Some(preedit);
        self.composition = Some(composition);
        self
    }

    fn attr(mut self, name: &'static str, value: SnapshotValue) -> Self {
        self.attrs.push((name, value));
        self
    }

    fn width(mut self, value: f32) -> Self {
        self.styles.push(width(value));
        self
    }

    fn caret(mut self, caret: usize) -> Self {
        self.caret = caret;
        self
    }

    fn selection(mut self, start: usize, end: usize) -> Self {
        self.selection = Some((start, end));
        self
    }

    fn focused(mut self) -> Self {
        self.focused = true;
        self
    }

    fn node(self, slot: u32) -> SnapshotNode {
        let mut attrs = vec![SnapshotAttr::new(
            "value",
            SnapshotValue::Text(self.value.to_owned()),
        )];
        attrs.extend(
            self.attrs
                .into_iter()
                .map(|(name, value)| SnapshotAttr::new(name, value)),
        );
        SnapshotNode::Element(SnapshotElement::new(
            node(slot),
            "text-input",
            attrs,
            StyleList::from_vec({
                let mut styles = classes("");
                styles.extend(self.styles);
                styles
            }),
            Some(TextEditState::new(
                self.caret,
                self.caret,
                self.selection,
                self.preedit.map(str::to_owned),
                self.composition,
            )),
            SnapshotSemantics::default().with_label("editor"),
            Vec::new(),
        ))
    }
}

fn page(child: SnapshotNode) -> Vec<SnapshotNode> {
    page_with_height(child, None)
}

fn page_with_height(child: SnapshotNode, height_value: Option<f32>) -> Vec<SnapshotNode> {
    // 顶层元素会随根 flex 增长（`with_grow`）；固定高度的盒子放在页面内部，
    // 输入才能在受限高度里用自己的内部滚动。
    let mut box_styles = classes("flex-col");
    box_styles.push(width(600.0));
    if let Some(height_value) = height_value {
        box_styles.push(StyleDeclaration::inline(
            Property::Height,
            StyleValue::Length(px(height_value)),
        ));
    }
    let box_node = SnapshotNode::Element(SnapshotElement::new(
        node(3),
        "view",
        Vec::new(),
        StyleList::from_vec(box_styles),
        None,
        SnapshotSemantics::default(),
        vec![child],
    ));
    let mut page_styles = classes("flex-col");
    page_styles.push(width(600.0));
    vec![SnapshotNode::Element(SnapshotElement::new(
        node(1),
        "view",
        Vec::new(),
        StyleList::from_vec(page_styles),
        None,
        SnapshotSemantics::default(),
        vec![box_node],
    ))]
}

fn snapshot(roots: Vec<SnapshotNode>, focus: Option<NodeId>) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, focus, Appearance::Light, Vec::new(), 1)
}

fn scene_of(snapshot: &PresentationSnapshot) -> Scene {
    Scene::build(snapshot, viewport()).expect("scene")
}

fn scene_with_offsets(
    snapshot: &PresentationSnapshot,
    offsets: Vec<(NodeId, ScrollOffset)>,
) -> Scene {
    Scene::build_with(
        snapshot,
        viewport(),
        &SceneEnv::default().with_scroll_offsets(offsets),
        &InteractionPaths::default(),
    )
    .expect("scene with offsets")
}

fn editor(scene: &Scene) -> &zenui_render::SceneElement {
    scene.node(node(2)).expect("the input element")
}

#[test]
fn multiline_input_gets_a_rows_height_and_an_internal_scroll_container() {
    let input = Input::new("l1\nl2\nl3\nl4\nl5\nl6")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .caret(17)
        .focused()
        .node(2);
    // 固定 90 高度的页面让输入无法再随 flex 增长：两行的盒子必须内部滚动。
    let snapshot = snapshot(page_with_height(input, Some(90.0)), Some(node(2)));
    let scene = scene_of(&snapshot);
    let element = editor(&scene);

    let container = scene
        .scroll_container(Some(node(2)))
        .expect("the editor owns a scroll container");
    assert!(container.accepts_vertical(), "overflow-y defaults to auto");
    assert!(
        container.content_height() > container.padding_box().height,
        "six lines exceed the two-row box"
    );
    assert!(container.scrollable_y(), "the internal range is positive");
    assert!(
        element.rect().height < container.content_height(),
        "the box stays at rows height instead of growing"
    );

    // caret 在最后一行：显露在自己容器的偏移上，而不是外层。
    let changes = scene.scroll_offsets_to_reveal(node(2));
    let own = changes
        .iter()
        .find(|(container, _)| *container == Some(node(2)))
        .expect("the editor's own container scrolls");
    assert!(own.1.y() > 0, "the last line is revealed downwards");
    assert!(
        changes
            .iter()
            .all(|(container, _)| *container == Some(node(2))),
        "the editor's own container absorbs the whole reveal"
    );
}

#[test]
fn an_applied_offset_shifts_text_caret_and_selection_inside_the_input() {
    let input = Input::new("l1\nl2\nl3\nl4")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .caret(3)
        .selection(1, 4)
        .focused()
        .node(2);
    let snapshot = snapshot(page_with_height(input, Some(60.0)), Some(node(2)));
    let plain = scene_of(&snapshot);
    let shifted = scene_with_offsets(&snapshot, vec![(node(2), ScrollOffset::new(0, 12))]);

    let base_caret = plain.caret(node(2)).expect("caret geometry");
    let shifted_caret = shifted.caret(node(2)).expect("caret geometry");
    assert!(
        (shifted_caret.y - (base_caret.y - 12.0)).abs() < 0.5,
        "the input's own offset shifts its caret"
    );
    let base_run = plain.node(node(2)).expect("element").text()[0].baseline();
    let shifted_run = shifted.node(node(2)).expect("element").text()[0].baseline();
    assert!(
        (shifted_run - (base_run - 12.0)).abs() < 0.5,
        "glyph runs shift with the same offset"
    );
    let container = shifted.scroll_container(Some(node(2))).expect("container");
    assert_eq!(container.offset().y(), 12);
}

#[test]
fn caret_motion_moves_by_visual_lines_and_keeps_the_visual_x() {
    let input = Input::new("abcdef\nxy\nabcdefgh")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);

    let first_end = scene
        .caret_motion(node(2), 0, CaretMotion::LineEnd)
        .expect("line end");
    assert_eq!(first_end, 6);
    assert_eq!(
        scene.caret_motion(node(2), 7, CaretMotion::LineStart),
        Some(7)
    );
    assert_eq!(
        scene.caret_motion(node(2), 10, CaretMotion::LineStart),
        Some(10)
    );
    // 下移保持视觉 x：从第 1 行行首到第 2 行行首，再逐行。
    assert_eq!(scene.caret_motion(node(2), 0, CaretMotion::Down), Some(7));
    assert_eq!(scene.caret_motion(node(2), 7, CaretMotion::Down), Some(10));
    assert_eq!(scene.caret_motion(node(2), 10, CaretMotion::Down), None);
    assert_eq!(scene.caret_motion(node(2), 10, CaretMotion::Up), Some(7));
    assert_eq!(
        scene.caret_motion(node(2), 0, CaretMotion::PageDown),
        Some(10)
    );
    assert_eq!(
        scene.caret_motion(node(2), 10, CaretMotion::PageUp),
        Some(0)
    );

    // 第二行的 x 位置映射到第三行最近的 caret，而不是行首。
    let x = scene
        .node(node(2))
        .expect("element")
        .caret_at_value(9)
        .expect("caret at the end of the second line")
        .x;
    let down = scene
        .caret_motion(node(2), 9, CaretMotion::Down)
        .expect("down target");
    let down_rect = scene
        .node(node(2))
        .expect("element")
        .caret_at_value(down)
        .expect("target caret");
    assert!(down >= 10, "the target is on the third line");
    assert!(
        (down_rect.x - x).abs() <= 2.0,
        "the visual x is preserved across lines"
    );
}

#[test]
fn soft_wrapped_lines_participate_in_vertical_navigation() {
    let input = Input::new("aaaa bbbb cccc dddd")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .width(90.0)
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);
    let down = scene
        .caret_motion(node(2), 0, CaretMotion::Down)
        .expect("a wrapped visual line exists");
    assert!(down > 0, "the next visual line starts after the wrap");
    assert!(down <= 19);
    let up = scene
        .caret_motion(node(2), down, CaretMotion::Up)
        .expect("up returns to the first visual line");
    assert!(up < down);
}

#[test]
fn single_line_inputs_have_no_internal_container_or_vertical_navigation() {
    let input = Input::new("abcdef").caret(2).focused().node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);
    assert!(
        scene.scroll_container(Some(node(2))).is_none(),
        "a single-line editor does not own an internal scroll container"
    );
    for motion in [
        CaretMotion::Up,
        CaretMotion::Down,
        CaretMotion::PageUp,
        CaretMotion::PageDown,
    ] {
        assert!(
            scene.caret_motion(node(2), 2, motion).is_none(),
            "{motion:?} has no visual-line target on one line"
        );
    }
    // 单行 Home/End 仍是整段文本的端点。
    assert_eq!(
        scene.caret_motion(node(2), 2, CaretMotion::LineStart),
        Some(0)
    );
    assert_eq!(
        scene.caret_motion(node(2), 2, CaretMotion::LineEnd),
        Some(6)
    );
}

#[test]
fn placeholder_is_drawn_but_every_position_maps_to_value_zero() {
    let input = Input::new("")
        .attr(
            "placeholder",
            SnapshotValue::Text(String::from("type here")),
        )
        .caret(0)
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);
    let element = editor(&scene);

    let glyphs: usize = element.text().iter().map(|run| run.glyphs().len()).sum();
    assert_eq!(
        glyphs,
        "type here".chars().count(),
        "the placeholder is shaped and drawn"
    );
    let caret = element.caret_at_value(0).expect("caret at value zero");
    let mid = element.rect();
    let point = ScenePoint::new(mid.x + mid.width - 2.0, caret.y + 1.0);
    assert_eq!(
        element.caret_index(point),
        Some(0),
        "clicking the placeholder maps to value zero"
    );
    assert!(
        element.caret_at_value(1).is_none(),
        "the placeholder has no value offsets"
    );
}

#[test]
fn password_masking_keeps_caret_selection_offsets_and_uia_text_hidden() {
    let input = Input::new("abc")
        .attr("password", SnapshotValue::Bool(true))
        .caret(1)
        .selection(0, 2)
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);
    let element = editor(&scene);

    for offset in 0..=3 {
        assert!(
            element.caret_at_value(offset).is_some(),
            "value offset {offset} keeps caret geometry"
        );
    }
    let first = element.caret_at_value(0).expect("start");
    let second = element.caret_at_value(1).expect("middle");
    assert!(second.x > first.x, "masked glyphs keep their advance");

    let tree = accessibility::build(&snapshot, &scene, "test", true);
    let node = tree.node(node(2)).expect("accessible input");
    assert!(node.is_password(), "UIA exposes IsPassword");
    assert_eq!(node.value(), Some("\u{2022}\u{2022}\u{2022}"));
    assert!(
        !node.value().is_some_and(|value| value.contains('a')),
        "plaintext never reaches accessibility"
    );
}

#[test]
fn password_multiline_keeps_line_breaks_while_masking_characters() {
    let input = Input::new("ab\ncd")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .attr("password", SnapshotValue::Bool(true))
        .caret(5)
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);
    let element = editor(&scene);
    let glyphs: usize = element.text().iter().map(|run| run.glyphs().len()).sum();
    assert_eq!(
        glyphs, 4,
        "four masked characters, no glyph for the newline"
    );
    let first_line = element.caret_at_value(0).expect("first line caret");
    let second_line = element.caret_at_value(3).expect("second line caret");
    assert!(
        second_line.y > first_line.y,
        "the password keeps its visual line break"
    );

    let tree = accessibility::build(&snapshot, &scene, "test", true);
    let accessible = tree.node(node(2)).expect("accessible input");
    assert!(accessible.is_password());
    assert_eq!(
        accessible.value(),
        Some("\u{2022}\u{2022}\n\u{2022}\u{2022}"),
        "the masked document still exposes two lines"
    );
}

#[test]
fn composition_across_lines_keeps_the_value_display_mapping() {
    // 组合替换跨换行的值区间 (1, 4)，preedit "XY"：显示 "aXYd"。
    let input = Input::new("ab\ncd")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .caret(3)
        .selection(1, 4)
        .composing("XY", (1, 4))
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);
    let element = editor(&scene);
    let glyphs: usize = element.text().iter().map(|run| run.glyphs().len()).sum();
    assert_eq!(glyphs, 4, "the preedit replaces the selected newline span");
    let caret = scene.caret(node(2)).expect("caret geometry");
    let start = element.caret_at_value(1).expect("composition start caret");
    assert!(
        caret.y > start.y || caret.x > start.x,
        "the caret follows the preedit end across the line"
    );
    assert!(
        element.caret_at_value(1).is_some(),
        "IME candidate anchoring keeps the composition start offset"
    );
}

#[test]
fn rtl_line_edges_follow_the_direction() {
    let input = Input::new("\u{5e9}\u{5dc}\u{5d5}\u{5dd}\n\u{5d8}\u{5e7}\u{5e1}\u{5d8}")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("2")))
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = Scene::build_with(
        &snapshot,
        viewport(),
        &SceneEnv::default().with_direction(Direction::Rtl),
        &InteractionPaths::default(),
    )
    .expect("rtl scene");
    // RTL 的行首在视觉右端：Home 映射到 (x 最大处)，End 到 x 最小处。
    let home = scene
        .caret_motion(node(2), 2, CaretMotion::LineStart)
        .expect("line start");
    let end = scene
        .caret_motion(node(2), 2, CaretMotion::LineEnd)
        .expect("line end");
    let element = scene.node(node(2)).expect("element");
    let home_x = element.caret_at_value(home).expect("home caret").x;
    let end_x = element.caret_at_value(end).expect("end caret").x;
    assert!(home_x > end_x, "RTL start is the visual right edge");
}

#[test]
fn word_boundaries_follow_the_scene_segmentation_for_latin_and_cjk() {
    let input = Input::new("Hello world 你好世界")
        .caret(8)
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);

    // 拉丁词按空白切分；空白本身不是停止点。
    assert_eq!(scene.word_range(node(2), 2), Some((0, 5)));
    assert_eq!(scene.word_range(node(2), 8), Some((6, 11)));
    assert_eq!(scene.word_before(node(2), 8), Some(6));
    assert_eq!(scene.word_after(node(2), 8), Some(11));
    assert_eq!(
        scene.word_after(node(2), 11),
        Some(14),
        "Ctrl+Right from a word end skips the whitespace"
    );
    assert_eq!(scene.word_before(node(2), 6), Some(0));
    assert_eq!(scene.word_before(node(2), 0), None);
    assert_eq!(scene.word_after(node(2), 16), None);

    // 中文使用同一份分词语料：编译词典把四个字切成两个词。
    assert_eq!(scene.word_range(node(2), 12), Some((12, 14)));
    assert_eq!(scene.word_range(node(2), 15), Some((14, 16)));
    assert_eq!(scene.word_before(node(2), 14), Some(12));
    assert_eq!(scene.word_after(node(2), 14), Some(16));
    assert_eq!(
        scene.word_range(node(2), 16),
        Some((14, 16)),
        "the document end selects the last word"
    );
}

#[test]
fn triple_click_line_ranges_follow_visual_lines_and_exclude_the_newline() {
    let input = Input::new("ab\ncd\nef")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::Text(String::from("3")))
        .focused()
        .node(2);
    let snapshot = snapshot(page(input), Some(node(2)));
    let scene = scene_of(&snapshot);

    assert_eq!(scene.line_range(node(2), 1), Some((0, 2)));
    assert_eq!(
        scene.line_range(node(2), 2),
        Some((0, 2)),
        "the newline end belongs to the first visual line"
    );
    assert_eq!(scene.line_range(node(2), 4), Some((3, 5)));
    assert_eq!(scene.line_range(node(2), 7), Some((6, 8)));
}
