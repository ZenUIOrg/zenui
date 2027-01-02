//! 多行编辑器场景：内部滚动、caret 显露、行导航、占位符与密码掩码。

#![allow(unused_braces)]

use zenui::prelude::*;
use zenui_presentation::{
    Appearance, NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotNode, SnapshotSemantics,
    SnapshotValue, TextEditState,
};
use zenui_render::accessibility;
use zenui_render::{
    CaretMotion, InteractionPaths, Point as ScenePoint, Scene, SceneEnv, ScrollOffset, Viewport,
};

use crate::tw_fixture;

fn viewport() -> Viewport {
    Viewport::new(600.0, 400.0, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

/// 一个 `text-input` 叶子；属性按数据键顺序给出。
struct Input {
    attrs: Vec<(&'static str, SnapshotValue)>,
    css: Vec<String>,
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
            css: Vec::new(),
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
        self.css.push(format!("width: {value}px"));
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
            SnapshotValue::text(self.value.to_owned()),
        )];
        attrs.extend(
            self.attrs
                .into_iter()
                .map(|(name, value)| SnapshotAttr::new(name, value)),
        );
        SnapshotNode::Element(
            SnapshotElement::new(
                node(slot),
                "text-input",
                attrs,
                Some(TextEditState::new(
                    self.caret,
                    self.caret,
                    self.selection,
                    self.preedit.map(str::to_owned),
                    self.composition,
                )),
                SnapshotSemantics::default().with_label("editor"),
                Vec::new(),
            )
            .with_inline_decls(tw_fixture::join_css(&self.css)),
        )
    }
}

fn page(child: SnapshotNode) -> Vec<SnapshotNode> {
    page_with_height(child, None)
}

fn page_with_height(child: SnapshotNode, height_value: Option<f32>) -> Vec<SnapshotNode> {
    // 顶层元素会随根 flex 增长（`with_grow`）；固定高度的盒子放在页面内部，
    // 输入才能在受限高度里用自己的内部滚动。
    let mut box_css = vec![String::from("width: 600px")];
    if let Some(height_value) = height_value {
        box_css.push(format!("height: {height_value}px"));
    }
    let box_node = SnapshotNode::Element(
        SnapshotElement::new(
            node(3),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![child],
        )
        .with_style_set(tw_fixture::style_set("flex flex-col"))
        .with_inline_decls(tw_fixture::join_css(&box_css)),
    );
    vec![SnapshotNode::Element(tw_fixture::element(
        node(1),
        "view",
        "flex flex-col",
        "width: 600px",
        Vec::new(),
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
        .attr("rows", SnapshotValue::text(String::from("2")))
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
        .attr("rows", SnapshotValue::text(String::from("2")))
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
        .attr("rows", SnapshotValue::text(String::from("2")))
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
    assert!(down > 10, "the target is past the start of the third line");
    let chosen_dist = (down_rect.x - x).abs();
    let elem = scene.node(node(2)).expect("element");
    for candidate in 10..=18 {
        let cand_x = elem.caret_at_value(candidate).expect("candidate caret").x;
        assert!(
            chosen_dist <= (cand_x - x).abs() + 0.01,
            "chosen caret {down} (x={}, dist={chosen_dist}) must be the closest to x={x} on line 3 (candidate {candidate} had x={cand_x})",
            down_rect.x
        );
    }
}

#[test]
fn soft_wrapped_lines_participate_in_vertical_navigation() {
    let input = Input::new("aaaa bbbb cccc dddd")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("2")))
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
            SnapshotValue::text(String::from("type here")),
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
        .attr("rows", SnapshotValue::text(String::from("2")))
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
        .attr("rows", SnapshotValue::text(String::from("2")))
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
        .attr("rows", SnapshotValue::text(String::from("2")))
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
        scene.word_after(node(2), 5),
        Some(11),
        "Ctrl+Right from a Latin word end skips the whitespace to the next Latin word end"
    );
    assert_eq!(scene.word_before(node(2), 6), Some(0));
    assert_eq!(scene.word_before(node(2), 0), None);
    assert_eq!(scene.word_after(node(2), 16), None);

    #[cfg(feature = "complex-scripts")]
    {
        assert_eq!(
            scene.word_after(node(2), 11),
            Some(14),
            "Ctrl+Right from a word end skips the whitespace"
        );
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

    #[cfg(not(feature = "complex-scripts"))]
    {
        // 未编入内置词典时，Parley 按 WB999 将每个汉字独立成词边界。
        assert_eq!(
            scene.word_after(node(2), 11),
            Some(13),
            "Ctrl+Right without compiled dictionaries advances to the first CJK character"
        );
        assert_eq!(scene.word_range(node(2), 12), Some((12, 13)));
        assert_eq!(scene.word_range(node(2), 15), Some((15, 16)));
        assert_eq!(scene.word_before(node(2), 14), Some(13));
        assert_eq!(scene.word_after(node(2), 14), Some(15));
        assert_eq!(
            scene.word_range(node(2), 16),
            Some((15, 16)),
            "the document end selects the last CJK character"
        );
    }
}

#[test]
fn triple_click_line_ranges_follow_visual_lines_and_exclude_the_newline() {
    let input = Input::new("ab\ncd\nef")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("3")))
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

#[test]
fn vertical_first_hit_testing_never_jumps_lines_and_resolves_below_last_line_to_eof() {
    // 1. 多行 4 行高输入框，第 1 行很长、第 2 行很短，下方留大片空白。
    let text =
        "Building native Windows UI with Rust, Tailwind 4.3.5 cascade, and Pure\nTier-0 SDF.";
    let len = text.chars().count();
    let mut input = Input::new(text)
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(520.0)
        .focused();
    input.css.push(String::from("height: 120px"));
    input.css.push(String::from("padding: 8px 12px"));
    let snap = snapshot(page(input.node(2)), Some(node(2)));
    let scene = scene_of(&snap);
    let el = editor(&scene);
    let r = el.rect();

    let line1_mid = el.caret_at_value(45).expect("line 1 middle caret");
    let line2_end = el.caret_at_value(len).expect("line 2 end caret");
    assert!(line2_end.y > line1_mid.y, "line 2 must be below line 1");
    assert!(
        line1_mid.x > line2_end.x + 80.0,
        "line 1 middle x must lie far to the right of short line 2"
    );

    // 点击第 2 行正下方空白区域（即使水平对齐第 1 行中间的字符）：必须落到文档末尾而非跳回第 1 行！
    let below_last = ScenePoint::new(line1_mid.x, r.bottom() - 10.0);
    assert_eq!(
        el.caret_index(below_last),
        Some(len),
        "clicking blank area below last line must land at EOF, not jump to line 1"
    );

    // 点击第 2 行同一行右侧空白：必须落到第 2 行行尾而非跳到第 1 行。
    let right_of_line2 = ScenePoint::new(line1_mid.x, line2_end.y + line2_end.height * 0.5);
    assert_eq!(
        el.caret_index(right_of_line2),
        Some(len),
        "clicking to the right of short line 2 must stay on line 2 end"
    );

    // 2. 中间空行 `"long first line\n\nlong third line"`：点击空行右侧必须停在空行（偏移 16）。
    let empty_mid_text = "long first line\n\nlong third line";
    let empty_mid = Input::new(empty_mid_text)
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(400.0)
        .focused()
        .node(2);
    let em_snap = snapshot(page(empty_mid), Some(node(2)));
    let em_scene = scene_of(&em_snap);
    let em_el = editor(&em_scene);
    let mid_caret = em_el.caret_at_value(16).expect("empty middle line caret");
    let far_right_empty = ScenePoint::new(
        em_el.rect().right() - 12.0,
        mid_caret.y + mid_caret.height * 0.5,
    );
    assert_eq!(
        em_el.caret_index(far_right_empty),
        Some(16),
        "clicking to the right on an empty middle line must stay on the empty line"
    );

    // 3. 单行输入点击底部内边距：仍按水平位置定位到唯一行，而非强制跳到末尾。
    let mut single = Input::new("abcdefghij").width(300.0).focused();
    single.css.push(String::from("height: 44px"));
    single.css.push(String::from("padding: 12px 10px"));
    let s_snap = snapshot(page(single.node(2)), Some(node(2)));
    let s_scene = scene_of(&s_snap);
    let s_el = editor(&s_scene);
    let c2 = s_el.caret_at_value(2).expect("caret at 2");
    let bottom_pad_pt = ScenePoint::new(c2.x, s_el.rect().bottom() - 2.0);
    assert_eq!(
        s_el.caret_index(bottom_pad_pt),
        Some(2),
        "single-line input bottom padding must resolve by x on the sole line"
    );
}

#[test]
fn tight_caret_metrics_and_word_paragraph_at_point_precision() {
    // 1. 宽松行高 `line-height: 2.5` 下，光标高度紧贴字体内容盒（明显小于行框高度），
    //    同时点击行框顶部/底部行距留白仍准确命中，不出现垂直死区。
    let mut loose = Input::new("Alpha\nBeta")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("2")))
        .width(240.0)
        .caret(0)
        .focused();
    loose.css.push(String::from("font-size: 16px"));
    loose.css.push(String::from("line-height: 2.5"));
    let l_snap = snapshot(page(loose.node(2)), Some(node(2)));
    let l_scene = scene_of(&l_snap);
    let l_el = editor(&l_scene);
    let c0 = l_el.caret_at_value(0).expect("line 0 caret");
    let c1 = l_el.caret_at_value(6).expect("line 1 caret");
    let line_step = c1.y - c0.y;
    assert!(
        line_step >= 36.0 && c0.height < line_step * 0.75,
        "caret height ({}) must stay tight to font metrics instead of stretching to line-height ({line_step})",
        c0.height
    );
    // 点击行 0 下半 leading 留白（低于紧致光标底边但仍在行 0 的 40px 行框内）仍命中行 0。
    let leading_pt = ScenePoint::new(c0.x + 1.0, c0.bottom() + 4.0);
    assert!(
        l_el.caret_index(leading_pt).unwrap() <= 5,
        "clicking lower leading gap of line 0 must stay on line 0"
    );

    // 2. `word_range_at_point`：点击词尾右半字符仍选中该词，点击词间空白选中空白段。
    let words = Input::new("Ship   Batch").width(300.0).focused().node(2);
    let w_snap = snapshot(page(words), Some(node(2)));
    let w_scene = scene_of(&w_snap);
    let w_el = editor(&w_scene);
    let p_left = w_el.caret_at_value(3).expect("before 'p'");
    let p_right = w_el.caret_at_value(4).expect("after 'p'");
    let right_half_of_p = ScenePoint::new(
        p_left.x + (p_right.x - p_left.x) * 0.8,
        p_left.y + p_left.height * 0.5,
    );
    assert_eq!(
        w_el.caret_index(right_half_of_p),
        Some(4),
        "single-click on right half of 'p' places caret after 'p'"
    );
    assert_eq!(
        w_scene.word_range_at_point(node(2), right_half_of_p),
        Some((0, 4)),
        "double-clicking right half of 'p' must select 'Ship', never jump to 'Batch'"
    );
    let sp_left = w_el.caret_at_value(5).expect("middle space left");
    let sp_right = w_el.caret_at_value(6).expect("middle space right");
    let mid_space = ScenePoint::new(
        (sp_left.x + sp_right.x) * 0.5,
        sp_left.y + sp_left.height * 0.5,
    );
    assert_eq!(
        w_scene.word_range_at_point(node(2), mid_space),
        Some((4, 7)),
        "double-clicking whitespace run must select the contiguous whitespace run"
    );

    // 3. `paragraph_range` / `paragraph_range_at_point`：软换行整段选中 + CRLF 排除 `\r`。
    let wrapped = Input::new("aaaa bbbb cccc dddd\nsecond para")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(90.0)
        .focused()
        .node(2);
    let p_snap = snapshot(page(wrapped), Some(node(2)));
    let p_scene = scene_of(&p_snap);
    assert!(
        p_scene
            .caret_motion(node(2), 0, CaretMotion::Down)
            .is_some_and(|next| next < 19),
        "first paragraph must soft-wrap across >= 2 visual lines"
    );
    let c_first = editor(&p_scene).caret_at_value(2).expect("caret in para 1");
    assert_eq!(
        p_scene.paragraph_range_at_point(
            node(2),
            ScenePoint::new(c_first.x + 1.0, c_first.y + c_first.height * 0.5)
        ),
        Some((0, 19)),
        "triple-click on soft-wrapped paragraph must select entire logical paragraph"
    );
    assert_eq!(p_scene.paragraph_range(node(2), 22), Some((20, 31)));

    let crlf = Input::new("ab\r\ncd")
        .attr("multiline", SnapshotValue::Bool(true))
        .focused()
        .node(2);
    let crlf_snap = snapshot(page(crlf), Some(node(2)));
    let crlf_scene = scene_of(&crlf_snap);
    assert_eq!(
        crlf_scene.paragraph_range(node(2), 1),
        Some((0, 2)),
        "CRLF paragraph range must exclude trailing CR"
    );
    assert_eq!(crlf_scene.paragraph_range(node(2), 5), Some((4, 6)));
}

#[test]
fn tight_line_height_empty_line_rtl_bidi_crlf_and_single_line_upward_drag() {
    // 1. 负行距（`line-height: 0.6` 与 `1.0`）：三行保持独立视觉行，严禁 Step 1 兜底掩蔽第 1 行命中，
    //    且 `PageDown` 步长按 CSS 行框高度（而非膨胀的内容盒高度）计算。
    for lh in ["0.6", "1.0"] {
        let mut tight = Input::new("Alpha\nBeta\nGamma")
            .attr("multiline", SnapshotValue::Bool(true))
            .attr("rows", SnapshotValue::text(String::from("3")))
            .width(240.0)
            .focused();
        tight.css.push(String::from("font-size: 20px"));
        tight.css.push(format!("line-height: {lh}"));
        let t_snap = snapshot(page(tight.node(2)), Some(node(2)));
        let t_scene = scene_of(&t_snap);
        let t_el = editor(&t_scene);
        let c0 = t_el.caret_at_value(0).expect("line 0 caret");
        let c1 = t_el.caret_at_value(6).expect("line 1 caret");
        let c2 = t_el.caret_at_value(11).expect("line 2 caret");
        assert!(
            c1.y > c0.y + 4.0 && c2.y > c1.y + 4.0,
            "line-height: {lh} must keep distinct visual line y coordinates: c0={c0:?} c1={c1:?} c2={c2:?}"
        );
        assert_eq!(
            t_scene.caret_motion(node(2), 0, CaretMotion::Down),
            Some(6),
            "line-height: {lh} CaretMotion::Down must reach line 1"
        );
        // 严格验证第 0 行与中间第 1 行中心（不可能落入 Step 1 EOF 兜底）及负行距边界两侧精确归属。
        let y0_mid = c0.y + c0.height * 0.5;
        let y1_mid = c1.y + c1.height * 0.5;
        let boundary_01 = (y0_mid + y1_mid) * 0.5;
        assert_eq!(
            t_el.caret_index(ScenePoint::new(c0.x + 1.0, y0_mid)),
            Some(0),
            "line-height: {lh} line 0 center must resolve strictly to 0"
        );
        assert_eq!(
            t_el.caret_index(ScenePoint::new(c1.x + 1.0, y1_mid)),
            Some(6),
            "line-height: {lh} middle line 1 center must resolve strictly to 6 (not EOF 16 or line 0)"
        );
        assert_eq!(
            t_el.caret_index(ScenePoint::new(c0.x + 1.0, boundary_01 - 1.0)),
            Some(0),
            "line-height: {lh} 1px above CSS line 0/1 boundary must stay on line 0"
        );
        assert_eq!(
            t_el.caret_index(ScenePoint::new(c1.x + 1.0, boundary_01 + 1.0)),
            Some(6),
            "line-height: {lh} 1px below CSS line 0/1 boundary must enter line 1"
        );
    }

    // 紧行高（`20px * 0.6 = 12px` 行步距）下的 `PageDown`：48px 可见高应一次跨 4 行（不是按 21px 内容盒只跨 2 行）。
    let mut page_tight = Input::new("a\nb\nc\nd\ne\nf\ng\nh\ni\nj")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(200.0)
        .focused();
    page_tight.css.push(String::from("font-size: 20px"));
    page_tight.css.push(String::from("line-height: 0.6"));
    page_tight.css.push(String::from("height: 48px"));
    page_tight.css.push(String::from("padding: 0px"));
    page_tight.css.push(String::from("border-width: 0px"));
    let pt_snap = snapshot(page(page_tight.node(2)), Some(node(2)));
    let pt_scene = scene_of(&pt_snap);
    assert_eq!(
        pt_scene.caret_motion(node(2), 0, CaretMotion::PageDown),
        Some(8),
        "PageDown under tight line-height 0.6 (12px pitch in 48px box) must advance 4 lines to index 8"
    );

    // 2. 空中间行与空末行：`word_range_at_point` 必须返回 `None`，绝不跨 `\n` 误选邻行单词。
    let empty_mid = Input::new("alpha\n\nbeta")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(240.0)
        .focused()
        .node(2);
    let em_snap = snapshot(page(empty_mid), Some(node(2)));
    let em_scene = scene_of(&em_snap);
    let em_c = editor(&em_scene)
        .caret_at_value(6)
        .expect("empty middle line");
    assert_eq!(
        em_scene.word_range_at_point(
            node(2),
            ScenePoint::new(em_c.x + 4.0, em_c.y + em_c.height * 0.5)
        ),
        None,
        "double-clicking an empty middle line must not jump across newline to 'beta'"
    );

    let trailing_nl = Input::new("alpha\n")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(240.0)
        .focused()
        .node(2);
    let tn_snap = snapshot(page(trailing_nl), Some(node(2)));
    let tn_scene = scene_of(&tn_snap);
    let tn_r = editor(&tn_scene).rect();
    assert_eq!(
        tn_scene.word_range_at_point(node(2), ScenePoint::new(tn_r.x + 20.0, tn_r.bottom() - 4.0)),
        None,
        "double-clicking below an empty trailing line must not jump up to 'alpha'"
    );

    // 3. 单行输入向上拖出边框顶边：必须继续按水平 `x` 跟踪，不得硬折到偏移 0。
    let mut single = Input::new("abcdefghij").width(240.0).focused();
    single.css.push(String::from("height: 32px"));
    single.css.push(String::from("padding: 6px 10px"));
    let s_snap = snapshot(page(single.node(2)), Some(node(2)));
    let s_scene = scene_of(&s_snap);
    let s_el = editor(&s_scene);
    let c5 = s_el.caret_at_value(5).expect("caret at 5");
    assert_eq!(
        s_el.caret_index(ScenePoint::new(c5.x, s_el.rect().y - 3.0)),
        Some(5),
        "single-line drag above top border must still resolve horizontally by x"
    );

    // 4. RTL 多行下方空白与上方拖出：`word_range_at_point` 按逻辑首/末词解析而非视觉极值反向误选。
    let rtl_text = "\u{5e9}\u{5dc}\u{5d5}\u{5dd} \u{5e2}\u{5d5}\u{5dc}\u{5dd}";
    let mut rtl = Input::new(rtl_text)
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(260.0)
        .focused();
    rtl.css.push(String::from("height: 110px"));
    rtl.css.push(String::from("direction: rtl"));
    let r_snap = snapshot(page(rtl.node(2)), Some(node(2)));
    let r_scene = Scene::build_with(
        &r_snap,
        viewport(),
        &SceneEnv::default().with_direction(Direction::Rtl),
        &InteractionPaths::default(),
    )
    .expect("rtl scene");
    let r_el = editor(&r_scene);
    let r_box = r_el.rect();
    let below_rtl = ScenePoint::new(r_box.x + 20.0, r_box.bottom() - 6.0);
    assert_eq!(r_el.caret_index(below_rtl), Some(9));
    assert_eq!(
        r_scene.word_range_at_point(node(2), below_rtl),
        Some((5, 9)),
        "RTL below-last-line double-click must select the logical last word, not the first"
    );
    let above_rtl = ScenePoint::new(r_box.x + 20.0, r_box.y - 10.0);
    assert_eq!(r_el.caret_index(above_rtl), Some(0));
    assert_eq!(
        r_scene.word_range_at_point(node(2), above_rtl),
        Some((0, 4)),
        "RTL above-top-border double-click must select the logical first word"
    );

    // 5. LTR 末行含尾随空格时，点击末行下方空白双击选中逻辑末词而非空格。
    let mut trail_sp = Input::new("hello ")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(240.0)
        .focused();
    trail_sp.css.push(String::from("height: 110px"));
    let ts_snap = snapshot(page(trail_sp.node(2)), Some(node(2)));
    let ts_scene = scene_of(&ts_snap);
    let ts_box = editor(&ts_scene).rect();
    assert_eq!(
        ts_scene.word_range_at_point(
            node(2),
            ScenePoint::new(ts_box.x + 30.0, ts_box.bottom() - 6.0)
        ),
        Some((0, 5)),
        "below-last-line double-click on trailing space must select 'hello', not the space"
    );

    // 6. CRLF：第 0 行右侧双击选 `"ab"` 而非 `"cd"`；`\r\n` 缝隙偏移 3 归属首段 `(0, 2)` 而非末段 `(8, 10)`。
    let crlf3 = Input::new("ab\r\ncd\r\nef")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("4")))
        .width(240.0)
        .focused()
        .node(2);
    let c3_snap = snapshot(page(crlf3), Some(node(2)));
    let c3_scene = scene_of(&c3_snap);
    let c3_el = editor(&c3_scene);
    let c0_end = c3_el.caret_at_value(2).expect("end of line 0");
    assert_eq!(
        c3_scene.word_range_at_point(
            node(2),
            ScenePoint::new(c3_el.rect().right() - 8.0, c0_end.y + c0_end.height * 0.5)
        ),
        Some((0, 2)),
        "CRLF right-of-line-0 double-click must select 'ab', not 'cd'"
    );
    assert_eq!(
        c3_scene.paragraph_range(node(2), 3),
        Some((0, 2)),
        "CRLF gap index 3 must resolve to paragraph 0 (0..2), not last paragraph"
    );

    // 7. 混合 BiDi（LTR 基准嵌入 RTL 词）：点在视觉最左希伯来字母 `'ם'` 上必须选中希伯来词 `(4, 8)` 而非空格 `(3, 4)`。
    let bidi = Input::new("abc \u{5e9}\u{5dc}\u{5d5}\u{5dd} def")
        .width(300.0)
        .focused()
        .node(2);
    let b_snap = snapshot(page(bidi), Some(node(2)));
    let b_scene = scene_of(&b_snap);
    let b_el = editor(&b_scene);
    let c_space = b_el.caret_at_value(3).expect("space before hebrew");
    let c_mem_right = b_el.caret_at_value(7).expect("mem right edge");
    let c_vav_right = b_el.caret_at_value(6).expect("vav right edge");
    let char_w = (c_vav_right.x - c_mem_right.x).abs().max(4.0);
    // 视觉最左的 `'ם'` 位于 `c_mem_right.x - char_w * 0.5`。
    let on_mem = ScenePoint::new(
        (c_mem_right.x - char_w * 0.5).max(c_space.x + 1.0),
        c_mem_right.y + c_mem_right.height * 0.5,
    );
    assert_eq!(
        b_scene.word_range_at_point(node(2), on_mem),
        Some((4, 8)),
        "double-clicking leftmost RTL glyph in mixed BiDi line must select the RTL word, not preceding space"
    );

    // 8. CRLF 行首/空行绝不拆裂 `\r\n`：点在 `"ab\r\ncd"` 第 1 行左缘必须返回 4（非 3），
    //    `word_range_at_point`/`paragraph_range_at_point` 命中 `"cd"`，空 CRLF 行归属空段 `(4, 4)`。
    let crlf_c4 = c3_el.caret_at_value(4).expect("CRLF line 1 start");
    let crlf_line1_left = ScenePoint::new(crlf_c4.x + 1.0, crlf_c4.y + crlf_c4.height * 0.5);
    assert_eq!(
        c3_el.caret_index(crlf_line1_left),
        Some(4),
        "clicking left edge of CRLF line 1 must return 4, never split CRLF at 3"
    );
    assert_eq!(
        c3_scene.word_range_at_point(node(2), crlf_line1_left),
        Some((4, 6)),
        "double-clicking CRLF line 1 start must select 'cd', not 'ab'"
    );
    assert_eq!(
        c3_scene.paragraph_range_at_point(node(2), crlf_line1_left),
        Some((4, 6)),
        "triple-clicking CRLF line 1 start must select paragraph 'cd', not 'ab'"
    );
    assert_eq!(
        c3_scene.caret_motion(node(2), 0, CaretMotion::Down),
        Some(4)
    );
    assert_eq!(
        c3_scene.caret_motion(node(2), 5, CaretMotion::LineStart),
        Some(4)
    );
    assert_eq!(
        c3_scene.caret_motion(node(2), 0, CaretMotion::LineEnd),
        Some(2)
    );
    assert_eq!(c3_scene.line_range(node(2), 0), Some((0, 2)));
    assert_eq!(c3_scene.line_range(node(2), 4), Some((4, 6)));
    assert_eq!(
        c3_el.caret_at_value(3),
        c3_el.caret_at_value(2),
        "programmatic caret at CRLF interior index 3 must stay anchored at line 0 end"
    );

    for (raw, empty_idx) in [("ab\r\n", 4usize), ("ab\r\n\r\ncd", 4usize)] {
        let crlf_empty = Input::new(raw)
            .attr("multiline", SnapshotValue::Bool(true))
            .attr("rows", SnapshotValue::text(String::from("4")))
            .width(240.0)
            .focused()
            .node(2);
        let ce_snap = snapshot(page(crlf_empty), Some(node(2)));
        let ce_scene = scene_of(&ce_snap);
        let ce_el = editor(&ce_scene);
        let ce_c = ce_el.caret_at_value(empty_idx).expect("empty CRLF line");
        let ce_pt = ScenePoint::new(ce_c.x + 8.0, ce_c.y + ce_c.height * 0.5);
        assert_eq!(
            ce_el.caret_index(ce_pt),
            Some(empty_idx),
            "empty CRLF line in {raw:?} must return {empty_idx}, never split CRLF"
        );
        assert_eq!(
            ce_scene.word_range_at_point(node(2), ce_pt),
            None,
            "double-clicking empty CRLF line in {raw:?} must return None"
        );
        assert_eq!(
            ce_scene.paragraph_range_at_point(node(2), ce_pt),
            Some((empty_idx, empty_idx)),
            "triple-clicking empty CRLF line in {raw:?} must stay on empty paragraph"
        );
    }

    // 9. 独立 `\r` 与 `white-space: normal` 的 `paragraph_ranges` 与整形硬换行单源一致。
    let lone_cr = Input::new("ab\rcd")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("3")))
        .width(240.0)
        .focused()
        .node(2);
    let cr_snap = snapshot(page(lone_cr), Some(node(2)));
    let cr_scene = scene_of(&cr_snap);
    assert_eq!(cr_scene.paragraph_range(node(2), 0), Some((0, 2)));
    assert_eq!(cr_scene.paragraph_range(node(2), 4), Some((3, 5)));

    let lone_cr_trail = Input::new("ab\r")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("3")))
        .width(240.0)
        .focused()
        .node(2);
    let crt_snap = snapshot(page(lone_cr_trail), Some(node(2)));
    let crt_scene = scene_of(&crt_snap);
    let crt_c = editor(&crt_scene)
        .caret_at_value(3)
        .expect("empty line after lone CR");
    let crt_pt = ScenePoint::new(crt_c.x + 8.0, crt_c.y + crt_c.height * 0.5);
    assert_eq!(crt_scene.word_range_at_point(node(2), crt_pt), None);
    assert_eq!(
        crt_scene.paragraph_range_at_point(node(2), crt_pt),
        Some((3, 3))
    );

    let mut collapsed_ws = Input::new("ab\ncd")
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("2")))
        .width(240.0)
        .focused();
    collapsed_ws.css.push(String::from("white-space: normal"));
    let cw_snap = snapshot(page(collapsed_ws.node(2)), Some(node(2)));
    let cw_scene = scene_of(&cw_snap);
    assert_eq!(
        cw_scene.paragraph_range(node(2), 0),
        Some((0, 5)),
        "white-space: normal collapses newline into space, so paragraph_range must stay a single paragraph"
    );

    // 10. 截断多行（`-webkit-line-clamp: 2; text-overflow: ellipsis`）：
    //     末行下方点击返回可见前缀末尾（严格 `< value_chars`），与 `word_range_at_point` / `paragraph_range_at_point` / `line_range` 一致，
    //     同时程序化 `caret_at_value(value_chars)` 仍返回可见末尾且 `value_chars + 1` 返回 `None`。
    let long_val = "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj";
    let long_len = long_val.chars().count();
    let mut clamped = Input::new(long_val)
        .attr("multiline", SnapshotValue::Bool(true))
        .attr("rows", SnapshotValue::text(String::from("5")))
        .width(120.0)
        .focused();
    clamped.css.push(String::from("height: 140px"));
    clamped.css.push(String::from("-webkit-line-clamp: 2"));
    clamped.css.push(String::from("overflow: hidden"));
    clamped.css.push(String::from("text-overflow: ellipsis"));
    let cl_snap = snapshot(page(clamped.node(2)), Some(node(2)));
    let cl_scene = scene_of(&cl_snap);
    let cl_el = editor(&cl_scene);
    let below_clamped = ScenePoint::new(cl_el.rect().x + 12.0, cl_el.rect().bottom() - 6.0);
    let clamped_hit = cl_el
        .caret_index(below_clamped)
        .expect("below clamped line caret");
    assert!(
        clamped_hit > 0 && clamped_hit < long_len,
        "below-last-line click on clamped multiline must clamp to visible prefix (< {long_len}), got {clamped_hit}"
    );
    let clamped_para = cl_scene
        .paragraph_range_at_point(node(2), below_clamped)
        .expect("clamped paragraph");
    assert_eq!(clamped_para.1, clamped_hit);
    let clamped_line = cl_scene
        .line_range(node(2), clamped_hit)
        .expect("clamped line");
    assert_eq!(clamped_line.1, clamped_hit);
    let clamped_word = cl_scene
        .word_range_at_point(node(2), below_clamped)
        .expect("clamped word");
    assert!(clamped_word.1 <= clamped_hit);
    assert_eq!(
        cl_el.caret_at_value(long_len),
        cl_el.caret_at_value(clamped_hit),
        "programmatic caret at full value_len must clamp to visible end geometry"
    );
    assert_eq!(
        cl_el.caret_at_value(long_len + 1),
        None,
        "out-of-bounds value_len + 1 must still return None"
    );
}
