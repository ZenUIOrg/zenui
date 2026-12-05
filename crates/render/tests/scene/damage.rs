#![allow(unused_braces)]

//! 验收：damage 计算、绘制记录复用与整客户区回退（ADR-0042）。
//!
//! 每个场景先构建并“呈现”一帧，再构建下一帧并读取 [`PaintStats`]：
//! damage 必须是画面变化的保守超集，未变化的元素不重建记录，无法证明
//! 局部差异完整时必须整客户区回退并计入计数。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui_presentation::{NodeRef, PresentationSnapshot};
use zenui_render::{
    Damage, InteractionPaths, PaintCache, PaintStats, Rect, Scene, SceneCache, SceneEnv, Viewport,
};

fn viewport(width: f32, height: f32) -> Viewport {
    Viewport::new(width, height, 1.0).expect("viewport")
}

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn text_node(slot: u32, value: &str) -> SnapshotNode {
    SnapshotNode::Text(SnapshotText::new(
        node(slot).presentation_key(),
        value.to_owned(),
    ))
}

fn element(
    slot: u32,
    tag: &'static str,
    styles: Vec<StyleDeclaration>,
    children: Vec<SnapshotNode>,
) -> SnapshotNode {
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

fn text_element(slot: u32, text_slot: u32, value: &str) -> SnapshotNode {
    element(slot, "text", Vec::new(), vec![text_node(text_slot, value)])
}

fn snapshot(
    revision: u64,
    appearance: Appearance,
    focus: Option<NodeId>,
    roots: Vec<SnapshotNode>,
) -> PresentationSnapshot {
    PresentationSnapshot::new(roots, focus, appearance, Vec::new(), revision)
}

fn width(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Width, StyleValue::Length(px(value)))
}

fn height(value: f32) -> StyleDeclaration {
    StyleDeclaration::inline(Property::Height, StyleValue::Length(px(value)))
}

/// 一列行；`id` 跨 revision 稳定，行与文本元素的槽位由它派生。
fn rows_snapshot_with(
    revision: u64,
    appearance: Appearance,
    rows: &[(u32, &str)],
) -> PresentationSnapshot {
    let children = rows
        .iter()
        .map(|(id, value)| {
            element(
                1000 + id,
                "view",
                Vec::new(),
                vec![text_element(2000 + id, 3000 + id, value)],
            )
        })
        .collect();
    snapshot(
        revision,
        appearance,
        None,
        vec![element(1, "view", vec![width(300.0)], children)],
    )
}

fn rows_snapshot(revision: u64, rows: &[(u32, &str)]) -> PresentationSnapshot {
    rows_snapshot_with(revision, Appearance::Light, rows)
}

struct Fixture {
    cache: SceneCache,
    paint: PaintCache,
    viewport: Viewport,
    env: SceneEnv,
    paths: InteractionPaths,
}

impl Fixture {
    fn new(width: f32, height: f32) -> Self {
        Self {
            cache: SceneCache::new(),
            paint: PaintCache::new(),
            viewport: viewport(width, height),
            env: SceneEnv::default(),
            paths: InteractionPaths::default(),
        }
    }

    /// 构建并模拟一次成功呈现：准备记录后立即提交。
    fn present(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
    ) -> (Scene, PaintStats) {
        self.sync_theme(snapshot);
        let scene = Scene::build_cached_with_delta(
            snapshot,
            delta,
            self.viewport,
            &self.env,
            &self.paths,
            &mut self.cache,
        )
        .expect("the retained build succeeds");
        let stats = self.paint.prepare(&scene);
        self.paint.commit();
        (scene, stats)
    }

    /// 环境变化（滚动、hover、pointer 瞬态）后的重建与呈现。
    fn present_env(&mut self, snapshot: &PresentationSnapshot) -> (Scene, PaintStats) {
        self.sync_theme(snapshot);
        let scene = Scene::build_cached(
            snapshot,
            self.viewport,
            &self.env,
            &self.paths,
            &mut self.cache,
        )
        .expect("the retained build succeeds");
        let stats = self.paint.prepare(&scene);
        self.paint.commit();
        (scene, stats)
    }

    /// 与宿主一致：外观选择内建主题，绘制调色板随场景派生。
    fn sync_theme(&mut self, snapshot: &PresentationSnapshot) {
        let theme = match snapshot.appearance() {
            Appearance::Dark => zenui::style::theme::Theme::dark(),
            Appearance::Light => zenui::style::theme::Theme::light(),
        };
        if self.env.theme() != &theme {
            self.env = self.env.clone().with_theme(theme);
        }
    }
}

fn assert_covers(damage: &Damage, rect: Rect, context: &str) {
    assert!(
        damage.intersects(rect),
        "{context}: damage {:?} does not cover {rect:?}",
        damage.rects()
    );
}

fn rect_bits(rect: Rect) -> [u32; 4] {
    [
        rect.x.to_bits(),
        rect.y.to_bits(),
        rect.width.to_bits(),
        rect.height.to_bits(),
    ]
}

/// 绘制状态签名；不含矩形，位置变化单独比较。
fn element_signature(element: &zenui_render::SceneElement) -> Vec<u64> {
    let mut signature = Vec::new();
    signature.push(match element.visual() {
        zenui_render::Visual::Container => 0,
        zenui_render::Visual::Text => 1,
        zenui_render::Visual::Button { pressed } => 2 + u64::from(pressed),
        zenui_render::Visual::Checkbox { checked } => 4 + u64::from(checked),
        zenui_render::Visual::TextInput => 6,
        zenui_render::Visual::Icon => 7,
        zenui_render::Visual::Image => 8,
    });
    for flag in [
        element.disabled(),
        element.hovered(),
        element.pointer_pressed(),
        element.focused(),
    ] {
        signature.push(u64::from(flag));
    }
    let style = element.resolved_style();
    signature.push(u64::from(style.opacity().to_bits()));
    signature.push(u64::from(style.font_size().to_bits()));
    signature.push(u64::from(style.background().is_some()));
    signature.push(u64::from(style.text_color().is_some()));
    signature.push(u64::from(style.border_width().unwrap_or(0.0).to_bits()));
    signature.push(u64::from(style.radius().to_bits()));
    for run in element.text() {
        signature.push(u64::from(run.font_size().to_bits()));
        signature.push(u64::from(run.baseline().to_bits()));
        for glyph in run.glyphs() {
            signature.push(u64::from(glyph.id));
            signature.push(u64::from(glyph.x.to_bits()));
            signature.push(u64::from(glyph.y.to_bits()));
            signature.push(u64::from(glyph.advance.to_bits()));
        }
    }
    signature
}

/// 两个场景之间影响绘制的差异。
#[derive(Default)]
struct PaintedChanges {
    /// 绘制输入变化（文本、视觉、样式）的元素。
    changed: Vec<NodeId>,
    /// 绘制输入不变、只有矩形移动的元素：旧矩形与新矩形。
    moved: Vec<(NodeId, Rect, Rect)>,
    /// 上一个场景存在、当前场景消失的元素及其旧矩形。
    vanished: Vec<(NodeId, Rect)>,
}

/// 比较两个场景的绘制状态。
fn painted_changes(before: &Scene, after: &Scene) -> PaintedChanges {
    let mut changes = PaintedChanges::default();
    for element in after.elements() {
        let Some(previous) = before.node(element.id()) else {
            changes.changed.push(element.id());
            continue;
        };
        if element_signature(previous) != element_signature(element) {
            changes.changed.push(element.id());
        } else if rect_bits(previous.rect()) != rect_bits(element.rect()) {
            changes
                .moved
                .push((element.id(), previous.rect(), element.rect()));
        }
    }
    changes.vanished = before
        .elements()
        .iter()
        .filter(|element| after.node(element.id()).is_none())
        .map(|element| (element.id(), element.rect()))
        .collect();
    changes
}

#[test]
fn a_text_edit_damages_the_old_and_new_editor_box() {
    let editing = |revision: u64, value: &str| {
        let chars = value.chars().count();
        let text_input = SnapshotElement::new(
            node(2),
            "text-input",
            vec![SnapshotAttr::new(
                "value",
                SnapshotValue::Text(value.to_owned()),
            )],
            StyleList::from_vec(vec![width(200.0)]),
            Some(TextEditState::new(chars, chars, None, None, None)),
            SnapshotSemantics::default().with_label("draft"),
            Vec::new(),
        );
        snapshot(
            revision,
            Appearance::Light,
            Some(node(2)),
            vec![element(
                1,
                "view",
                vec![width(400.0)],
                vec![SnapshotNode::Element(text_input)],
            )],
        )
    };
    let mut fixture = Fixture::new(600.0, 400.0);
    let first = editing(1, "ab");
    let (scene1, first_stats) = fixture.present(&first, None);
    assert!(
        first_stats.full_rebuild(),
        "the first frame is a full fallback"
    );
    let second = editing(2, "abc");
    let delta = PresentationDelta::between(&first, &second).expect("a contiguous delta");
    let (scene2, stats) = fixture.present(&second, Some(&delta));

    assert!(!stats.full_rebuild(), "a local text edit stays partial");
    let editor = node(2);
    let old_rect = scene1.node(editor).expect("editor").rect();
    let new_rect = scene2.node(editor).expect("editor").rect();
    assert_covers(stats.damage(), old_rect, "old editor box");
    assert_covers(stats.damage(), new_rect, "new editor box");
    assert!(stats.elements_rebuilt() >= 1, "the editor record rebuilt");
    assert!(
        stats.elements_rebuilt() <= 3,
        "only the editor and its ancestors rebuild, got {}",
        stats.elements_rebuilt()
    );
    assert!(stats.damaged_elements() >= 1);
    assert!(stats.damage_area() >= (old_rect.width * old_rect.height) as u64);
}

#[test]
fn inserted_and_removed_rows_damage_the_vanished_region_and_pushed_siblings() {
    let first = rows_snapshot(1, &[(10, "alpha"), (11, "beta"), (12, "gamma")]);
    let second = rows_snapshot(
        2,
        &[(10, "alpha"), (13, "delta"), (11, "beta"), (12, "gamma")],
    );
    let mut fixture = Fixture::new(400.0, 300.0);
    let (scene1, _) = fixture.present(&first, None);
    let delta = PresentationDelta::between(&first, &second).expect("a contiguous delta");
    let (scene2, stats) = fixture.present(&second, Some(&delta));
    assert!(!stats.full_rebuild(), "an insertion stays partial");

    // 新元素、被推挤的兄弟与消失元素：旧/新矩形都必须进入 damage。
    for element in scene2.elements() {
        let new_rect = element.rect();
        match scene1.node(element.id()) {
            None => assert_covers(stats.damage(), new_rect, "inserted element"),
            Some(previous) if rect_bits(previous.rect()) != rect_bits(new_rect) => {
                assert_covers(stats.damage(), previous.rect(), "pushed element old");
                assert_covers(stats.damage(), new_rect, "pushed element new");
            }
            Some(_) => {}
        }
    }
    let third = rows_snapshot(3, &[(10, "alpha"), (11, "beta")]);
    let delta = PresentationDelta::between(&second, &third).expect("a contiguous delta");
    let (_, removed_stats) = fixture.present(&third, Some(&delta));
    let vanished = scene2.node(node(1012)).expect("the removed row").rect();
    assert_covers(removed_stats.damage(), vanished, "the removed row region");
}

#[test]
fn scrolling_damages_the_viewport_and_reuses_records() {
    // 没有 shaping 可见性变化的滚动：文字远离视口上下缘。
    let document = snapshot(
        1,
        Appearance::Light,
        None,
        vec![element(
            1,
            "view",
            vec![width(300.0)],
            vec![
                text_element(10, 11, "header"),
                element(12, "view", vec![width(300.0), height(800.0)], Vec::new()),
            ],
        )],
    );
    let mut fixture = Fixture::new(600.0, 400.0);
    fixture.present(&document, None);
    fixture.env = fixture.env.with_scroll_offset(5);
    let (scene, stats) = fixture.present_env(&document);
    assert_eq!(scene.scroll_offset(), 5);
    assert!(!stats.full_rebuild(), "scrolling stays partial");
    assert_eq!(
        stats.damage_area(),
        600 * 400,
        "scrolling damages the viewport"
    );
    assert!(
        stats.elements_rebuilt() <= 1,
        "only the scrollbar overlay rebuilds, got {}",
        stats.elements_rebuilt()
    );
    assert!(
        stats.damaged_elements() > 0,
        "visible elements intersect damage"
    );
}

#[test]
fn a_caret_blink_damages_only_the_caret() {
    let text_input = SnapshotElement::new(
        node(2),
        "text-input",
        vec![SnapshotAttr::new(
            "value",
            SnapshotValue::Text(String::from("hello")),
        )],
        StyleList::from_vec(vec![width(200.0)]),
        Some(TextEditState::new(5, 5, None, None, None)),
        SnapshotSemantics::default(),
        Vec::new(),
    );
    let document = snapshot(
        1,
        Appearance::Light,
        Some(node(2)),
        vec![element(
            1,
            "view",
            vec![width(400.0)],
            vec![SnapshotNode::Element(text_input)],
        )],
    );
    let mut fixture = Fixture::new(600.0, 400.0);
    let (scene, _) = fixture.present(&document, None);
    let caret = scene.caret(node(2)).expect("a focused caret");

    // 同一快照、同一环境：只翻转绘制可见性。
    let mut hidden = Scene::build_cached(
        &document,
        fixture.viewport,
        &fixture.env,
        &fixture.paths,
        &mut fixture.cache,
    )
    .expect("the same scene rebuilds");
    hidden.set_caret_visible(false);
    let stats = fixture.paint.prepare(&hidden);
    fixture.paint.commit();
    assert!(stats.damage_area() < 600 * 400, "the blink is local");
    assert_covers(stats.damage(), caret, "the hidden caret rect");
    assert_eq!(
        stats.elements_rebuilt(),
        0,
        "visibility is a draw-time switch"
    );

    let mut shown = Scene::build_cached(
        &document,
        fixture.viewport,
        &fixture.env,
        &fixture.paths,
        &mut fixture.cache,
    )
    .expect("the same scene rebuilds again");
    shown.set_caret_visible(true);
    let stats = fixture.paint.prepare(&shown);
    assert_covers(stats.damage(), caret, "the shown caret rect");
    assert_eq!(stats.elements_rebuilt(), 0);
}

#[test]
fn focus_hover_and_press_damage_the_changed_control() {
    let control = SnapshotElement::new(
        node(2),
        "button",
        Vec::new(),
        StyleList::from_vec(vec![width(120.0)]),
        None,
        SnapshotSemantics::default().with_label("go"),
        Vec::new(),
    );
    let document = snapshot(
        1,
        Appearance::Light,
        None,
        vec![element(
            1,
            "view",
            vec![width(400.0)],
            vec![SnapshotNode::Element(control)],
        )],
    );
    let mut fixture = Fixture::new(600.0, 400.0);
    fixture.present(&document, None);
    let button = node(2);
    for env in [
        fixture.env.clone().with_hovered(Some(button)),
        fixture.env.clone().with_pressed(Some(button)),
        fixture
            .env
            .clone()
            .with_hovered(Some(button))
            .with_pressed(Some(button)),
    ] {
        fixture.env = env;
        let (scene, stats) = fixture.present_env(&document);
        let rect = scene.node(button).expect("button").rect();
        assert!(!stats.full_rebuild());
        assert_covers(stats.damage(), rect, "the hovered or pressed control");
        assert!(stats.elements_rebuilt() >= 1);
    }
}

#[test]
fn a_theme_switch_falls_back_to_the_whole_client() {
    let rows = rows_snapshot(1, &[(10, "alpha"), (11, "beta")]);
    let mut fixture = Fixture::new(600.0, 400.0);
    fixture.present(&rows, None);
    let dark = rows_snapshot_with(2, Appearance::Dark, &[(10, "alpha"), (11, "beta")]);
    let delta = PresentationDelta::between(&rows, &dark).expect("a contiguous delta");
    let (scene, stats) = fixture.present(&dark, Some(&delta));
    assert!(stats.full_rebuild(), "a palette change is a full fallback");
    assert_eq!(stats.damage_area(), 600 * 400);
    assert_eq!(
        stats.elements_rebuilt(),
        scene.visible_elements().count() as u64,
        "every visible record rebuilds"
    );
    assert!(stats.damage().is_full());
}

#[test]
fn a_viewport_change_falls_back_to_the_whole_client() {
    let document = rows_snapshot(1, &[(10, "alpha"), (11, "beta")]);
    let mut fixture = Fixture::new(600.0, 400.0);
    fixture.present(&document, None);
    fixture.viewport = viewport(600.0, 500.0);
    let (_, stats) = fixture.present(&document, None);
    assert!(stats.full_rebuild());
    assert_eq!(stats.damage_area(), 600 * 500);
}

#[test]
fn a_revision_gap_falls_back_to_the_whole_client() {
    let first = rows_snapshot(1, &[(10, "alpha")]);
    let second = rows_snapshot(2, &[(11, "beta")]);
    let mut fixture = Fixture::new(600.0, 400.0);
    fixture.present(&first, None);
    // 缺失 delta：布局全量重建，damage 无法逐元素证明完整。
    let (_, stats) = fixture.present(&second, None);
    assert!(stats.full_rebuild(), "a revision gap falls back");
    assert!(stats.damage().is_full());
    assert_eq!(stats.damage_area(), 600 * 400);
}

#[test]
fn an_unchanged_frame_has_no_damage_and_no_rebuild() {
    let document = rows_snapshot(1, &[(10, "alpha"), (11, "beta")]);
    let mut fixture = Fixture::new(600.0, 400.0);
    let (first_scene, _) = fixture.present(&document, None);
    // 环境代际前进但画面完全一致：重建场景，damage 必须为空。
    fixture.env = fixture.env.with_env_generation(7);
    let (second_scene, stats) = fixture.present_env(&document);
    assert_ne!(first_scene.cache_key(), second_scene.cache_key());
    assert!(stats.damage().is_empty(), "an idle rebuild damages nothing");
    assert_eq!(stats.elements_rebuilt(), 0);
    assert_eq!(stats.damaged_elements(), 0);
    assert_eq!(stats.damage_area(), 0);
    // 同一份场景重复准备返回同一结果，不重复重建记录。
    assert_eq!(stats, fixture.paint.prepare(&second_scene));
}

#[test]
fn randomized_changes_are_fully_covered_by_damage() {
    let mut fixture = Fixture::new(500.0, 300.0);
    let mut revision = 1_u64;
    let mut rows: Vec<(u32, String)> = (0..6)
        .map(|index| (10 + index as u32, format!("row {index}")))
        .collect();
    let mut previous = rows_snapshot(revision, &row_refs(&rows));
    let (mut previous_scene, _) = fixture.present(&previous, None);
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    for step in 0..24 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let choice = (state >> 33) as usize % 3;
        match choice {
            0 if !rows.is_empty() => {
                let index = (state >> 20) as usize % rows.len();
                rows[index].1 = format!("row {index} {step}");
            }
            1 => rows.push((40 + step as u32, format!("row {step} extra"))),
            _ if rows.len() > 1 => {
                let index = (state >> 20) as usize % rows.len();
                rows.remove(index);
            }
            _ => {}
        }
        revision += 1;
        let current = rows_snapshot(revision, &row_refs(&rows));
        let delta = PresentationDelta::between(&previous, &current).expect("a contiguous delta");
        let (scene, stats) = fixture.present(&current, Some(&delta));
        assert!(!stats.full_rebuild(), "step {step} stays incremental");
        let changes = painted_changes(&previous_scene, &scene);
        for id in changes.changed {
            if let Some(element) = scene.node(id) {
                assert_covers(
                    stats.damage(),
                    element.rect(),
                    &format!("step {step}: changed {id:?}"),
                );
            }
            if let Some(old) = previous_scene.node(id) {
                assert_covers(
                    stats.damage(),
                    old.rect(),
                    &format!("step {step}: old {id:?}"),
                );
            }
        }
        for (id, old, new) in changes.moved {
            assert_covers(
                stats.damage(),
                old,
                &format!("step {step}: moved {id:?} old"),
            );
            assert_covers(
                stats.damage(),
                new,
                &format!("step {step}: moved {id:?} new"),
            );
        }
        for (id, old) in changes.vanished {
            assert_covers(
                stats.damage(),
                old,
                &format!("step {step}: vanished {id:?}"),
            );
        }
        previous = current;
        previous_scene = scene;
    }
}

fn row_refs(rows: &[(u32, String)]) -> Vec<(u32, &str)> {
    rows.iter()
        .map(|(id, value)| (*id, value.as_str()))
        .collect()
}

#[test]
fn a_checked_visual_change_damages_the_control() {
    let checkbox = |revision: u64, checked: bool| {
        let control = SnapshotElement::new(
            node(2),
            "checkbox",
            vec![SnapshotAttr::new("checked", SnapshotValue::Bool(checked))],
            StyleList::from_vec(Vec::new()),
            None,
            SnapshotSemantics::default().with_label("done"),
            Vec::new(),
        );
        snapshot(
            revision,
            Appearance::Light,
            None,
            vec![element(
                1,
                "view",
                vec![width(400.0)],
                vec![SnapshotNode::Element(control)],
            )],
        )
    };
    let mut fixture = Fixture::new(600.0, 400.0);
    let first = checkbox(1, false);
    let (scene, _) = fixture.present(&first, None);
    let second = checkbox(2, true);
    let delta = PresentationDelta::between(&first, &second).expect("a contiguous delta");
    let (_, stats) = fixture.present(&second, Some(&delta));
    let control = scene.node(node(2)).expect("checkbox").rect();
    assert!(!stats.full_rebuild(), "a checked visual stays partial");
    assert_covers(stats.damage(), control, "the toggled checkbox");
    assert_eq!(
        stats.elements_rebuilt(),
        1,
        "only the checkbox record rebuilds"
    );
}

#[test]
fn selection_and_preedit_changes_damage_the_editor() {
    let editing = |revision: u64, edit: TextEditState| {
        let text_input = SnapshotElement::new(
            node(2),
            "text-input",
            vec![SnapshotAttr::new(
                "value",
                SnapshotValue::Text(String::from("hello")),
            )],
            StyleList::from_vec(vec![width(200.0)]),
            Some(edit),
            SnapshotSemantics::default(),
            Vec::new(),
        );
        snapshot(
            revision,
            Appearance::Light,
            Some(node(2)),
            vec![element(
                1,
                "view",
                vec![width(400.0)],
                vec![SnapshotNode::Element(text_input)],
            )],
        )
    };
    let mut fixture = Fixture::new(600.0, 400.0);
    let first = editing(1, TextEditState::new(5, 5, None, None, None));
    let (scene, _) = fixture.present(&first, None);
    let editor = scene.node(node(2)).expect("editor").rect();

    // 选中一段文本：selection 装饰进入记录与 damage。
    let selected = editing(2, TextEditState::new(5, 1, Some((1, 5)), None, None));
    let delta = PresentationDelta::between(&first, &selected).expect("a contiguous delta");
    let (_, stats) = fixture.present(&selected, Some(&delta));
    assert!(!stats.full_rebuild());
    assert_covers(stats.damage(), editor, "the selection editor");
    assert_eq!(stats.elements_rebuilt(), 1);

    // 组合中的 preedit：下划线装饰与显示文本变化。
    let composing = editing(
        3,
        TextEditState::new(2, 2, None, Some(String::from("ni")), Some((1, 1))),
    );
    let delta = PresentationDelta::between(&selected, &composing).expect("a contiguous delta");
    let (_, stats) = fixture.present(&composing, Some(&delta));
    assert!(!stats.full_rebuild());
    assert_covers(stats.damage(), editor, "the composing editor");
    assert!(stats.elements_rebuilt() >= 1);
}

#[test]
fn a_scale_change_falls_back_to_the_whole_client() {
    let document = rows_snapshot(1, &[(10, "alpha"), (11, "beta")]);
    let mut fixture = Fixture::new(600.0, 400.0);
    fixture.present(&document, None);
    // 逻辑视口不变、窗口 scale 变化：物理像素语义变了，必须整帧回退。
    fixture.viewport = Viewport::new(600.0, 400.0, 1.5).expect("scaled viewport");
    let (_, stats) = fixture.present(&document, None);
    assert!(stats.full_rebuild());
    assert_eq!(stats.damage_area(), 600 * 400);
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    zenui::style::parse_class_literal(text).expect("registered class tokens")
}

#[test]
fn a_focus_ring_damages_its_expanded_band_and_moves_nothing() {
    let page = element(
        1,
        "view",
        classes("p-4"),
        vec![element(
            2,
            "button",
            classes("focus-visible:ring focus-visible:outline-offset-2"),
            Vec::new(),
        )],
    );
    let document = snapshot(1, Appearance::Light, Some(node(2)), vec![page]);
    let mut fixture = Fixture::new(300.0, 200.0);
    let (plain, _) = fixture.present(&document, None);
    let rect = plain.node(node(2)).expect("button").rect();
    assert_eq!(
        plain
            .node(node(2))
            .expect("button")
            .resolved_style()
            .outline_width(),
        0.0,
        "pointer modality draws no ring"
    );

    fixture.env = fixture.env.clone().with_focus_visible(true);
    let (ringed, stats) = fixture.present_env(&document);
    let style = ringed.node(node(2)).expect("button").resolved_style();
    assert_eq!(style.outline_width(), 1.0);
    assert_eq!(style.outline_offset(), 8.0);
    assert_eq!(
        ringed.node(node(2)).expect("button").rect(),
        rect,
        "the ring occupies no layout space"
    );
    assert!(!stats.full_rebuild());
    assert_eq!(
        stats.elements_rebuilt(),
        1,
        "only the focused record changes"
    );
    let extent = style.outline_offset() + style.outline_width();
    let band = Rect::new(
        rect.x - extent,
        rect.y - extent,
        rect.width + extent * 2.0,
        rect.height + extent * 2.0,
    );
    assert_covers(stats.damage(), band, "the expanded focus ring band");

    // 环消失时，旧环带同样是需要清除的脏区。
    fixture.env = fixture.env.clone().with_focus_visible(false);
    let (again, stats) = fixture.present_env(&document);
    assert_eq!(again.node(node(2)).expect("button").rect(), rect);
    assert_eq!(
        again
            .node(node(2))
            .expect("button")
            .resolved_style()
            .outline_width(),
        0.0
    );
    assert_covers(stats.damage(), band, "the removed focus ring band");
}
