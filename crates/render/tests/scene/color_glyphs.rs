//! 彩色字形契约：应用交付字体的格式识别、fallback 链、显示映射与缓存身份。
//!
//! 这些用例不依赖系统字体或 GPU：每个字体资产都是 `zenui-test-support` 里
//! 检入的合成夹具。像素结果在 `tests/gpu.rs` 的彩色字形用例中断言；这里
//! 证明整形、caret/selection、辅助功能偏移与场景缓存完全不因彩色格式改变。

use zenui::prelude::*;
use zenui::style::StyleList;
use zenui::style::{parse_class_literal, px};
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotSemantics, SnapshotText,
    SnapshotValue, TextEditState,
};
use zenui_render::{
    ColorGlyphFormat, FontAsset, InteractionPaths, Point, Scene, SceneCache, SceneElement,
    SceneEnv, TextAssets, Viewport, accessibility,
};
use zenui_test_support::{
    COLOR_EMOJI_CBDT, COLOR_EMOJI_COLR, COLOR_EMOJI_MONO, COLOR_EMOJI_UNSUPPORTED, TUFFY,
};

const COLR_FAMILY: &str = "ZenUI Color Colr";
const CBDT_FAMILY: &str = "ZenUI Color Cbdt";
const MONO_FAMILY: &str = "ZenUI Color Mono";
const UNSUPPORTED_FAMILY: &str = "ZenUI Color Unsupported";
const EMOJI: &str = "\u{1F600}";

fn node(slot: u32) -> NodeId {
    NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation"))
}

fn viewport(width: f32, height: f32) -> Viewport {
    Viewport::new(width, height, 1.0).expect("viewport")
}

fn classes(text: &'static str) -> Vec<StyleDeclaration> {
    parse_class_literal(text).unwrap_or_else(|errors| panic!("{text:?}: {errors:?}"))
}

fn text_element(slot: u32, text_slot: u32, value: &str, size: Option<i32>) -> SnapshotNode {
    let mut styles = classes("");
    if let Some(size) = size {
        styles.push(StyleDeclaration::inline(
            Property::FontSize,
            StyleValue::Points(size),
        ));
        styles.push(StyleDeclaration::inline(
            Property::Width,
            StyleValue::Length(px(600.0)),
        ));
    }
    SnapshotNode::Element(SnapshotElement::new(
        node(slot),
        "text",
        Vec::new(),
        StyleList::from_vec(styles),
        None,
        SnapshotSemantics::default(),
        vec![SnapshotNode::Text(SnapshotText::new(
            node(text_slot).presentation_key(),
            value.to_owned(),
        ))],
    ))
}

fn input_element(
    slot: u32,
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
        StyleList::from_vec(classes("")),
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

fn assets(primary: &str, fallbacks: &[(&str, &[u8])]) -> TextAssets {
    let mut assets = match primary {
        "Tuffy" => TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY)),
        "Colr" => TextAssets::new(COLR_FAMILY).with_font(FontAsset::new(COLOR_EMOJI_COLR)),
        "Cbdt" => TextAssets::new(CBDT_FAMILY).with_font(FontAsset::new(COLOR_EMOJI_CBDT)),
        "Mono" => TextAssets::new(MONO_FAMILY).with_font(FontAsset::new(COLOR_EMOJI_MONO)),
        "Unsupported" => {
            TextAssets::new(UNSUPPORTED_FAMILY).with_font(FontAsset::new(COLOR_EMOJI_UNSUPPORTED))
        }
        other => panic!("unknown fixture {other}"),
    };
    for (family, bytes) in fallbacks {
        assets = assets
            .with_font(FontAsset::new(*bytes))
            .with_fallback_family(*family);
    }
    assets
}

fn cache(assets: TextAssets) -> SceneCache {
    SceneCache::with_text_assets(assets).expect("the fixture assets register")
}

fn build(cache: &mut SceneCache, snapshot: &PresentationSnapshot, width: f32) -> Scene {
    Scene::build_cached(
        snapshot,
        viewport(width, 300.0),
        &SceneEnv::default(),
        &InteractionPaths::default(),
        cache,
    )
    .expect("scene")
}

fn element(scene: &Scene, slot: u32) -> &SceneElement {
    scene
        .node(node(slot))
        .unwrap_or_else(|| panic!("no scene element for slot {slot}"))
}

fn runs_by_format(scene: &Scene, slot: u32, format: ColorGlyphFormat) -> usize {
    element(scene, slot)
        .text()
        .iter()
        .filter(|run| run.color_glyph_format() == format)
        .count()
}

/// 指定字体字节的 run 是否存在，且使用给定格式。
fn run_uses(scene: &Scene, slot: u32, font: &[u8], format: ColorGlyphFormat) -> bool {
    element(scene, slot).text().iter().any(|run| {
        run.font().data.as_ref() == font
            && run.color_glyph_format() == format
            && !run.glyphs().is_empty()
    })
}

#[test]
fn declared_formats_follow_the_fonts_actual_tables() {
    let value = format!("A {EMOJI}");
    for (fixture, family, font, format) in [
        (
            "Colr",
            COLR_FAMILY,
            COLOR_EMOJI_COLR,
            ColorGlyphFormat::Colr,
        ),
        (
            "Cbdt",
            CBDT_FAMILY,
            COLOR_EMOJI_CBDT,
            ColorGlyphFormat::Bitmap,
        ),
        (
            "Mono",
            MONO_FAMILY,
            COLOR_EMOJI_MONO,
            ColorGlyphFormat::Monochrome,
        ),
        (
            "Unsupported",
            UNSUPPORTED_FAMILY,
            COLOR_EMOJI_UNSUPPORTED,
            ColorGlyphFormat::Bitmap,
        ),
    ] {
        let mut cache = cache(assets(fixture, &[]));
        let snapshot = snapshot(1, vec![text_element(1, 2, &value, None)]);
        let scene = build(&mut cache, &snapshot, 400.0);
        assert!(
            run_uses(&scene, 1, font, format),
            "{fixture} runs report {format:?}"
        );
        assert_eq!(
            runs_by_format(&scene, 1, format),
            element(&scene, 1).text().len(),
            "{fixture}: every run uses the fixture font"
        );
        assert!(family.starts_with("ZenUI Color"));
    }
}

#[test]
fn app_delivered_fallback_chain_shapes_emoji_without_system_fonts() {
    let mut cache = cache(assets("Tuffy", &[(COLR_FAMILY, COLOR_EMOJI_COLR)]));
    let snapshot = snapshot(1, vec![text_element(1, 2, &format!("A {EMOJI}"), None)]);
    let scene = build(&mut cache, &snapshot, 400.0);

    assert!(
        run_uses(&scene, 1, TUFFY, ColorGlyphFormat::Monochrome),
        "the primary family shapes covered Latin text"
    );
    assert!(
        run_uses(&scene, 1, COLOR_EMOJI_COLR, ColorGlyphFormat::Colr),
        "the declared fallback family shapes the uncovered emoji"
    );
    let runs = element(&scene, 1).text();
    assert!(runs.len() >= 2, "the fixture produces a mixed-font line");
    for run in runs {
        let font = run.font().data.as_ref();
        assert!(
            font == TUFFY || font == COLOR_EMOJI_COLR,
            "no unregistered or system font substitutes for covered text"
        );
    }
}

#[test]
fn missing_color_font_is_an_explicit_asset_error() {
    let error = SceneCache::with_text_assets(
        TextAssets::new(COLR_FAMILY).with_font(FontAsset::new(COLOR_EMOJI_MONO)),
    )
    .err()
    .expect("the declared family is not in the delivered font");
    assert!(
        matches!(
            error,
            zenui_render::TextAssetError::UnknownPrimaryFamily { ref family } if family == COLR_FAMILY
        ),
        "{error:?}"
    );
}

#[test]
fn color_runs_keep_caret_selection_and_uia_offsets() {
    let value = format!("A{EMOJI}B");
    let characters = value.chars().count();
    let input = input_element(1, &value, characters, Some((1, 3)));
    let snapshot = focused_snapshot(1, node(1), vec![input]);
    let mut cache = cache(assets("Colr", &[]));
    let scene = build(&mut cache, &snapshot, 400.0);

    assert_eq!(
        runs_by_format(&scene, 1, ColorGlyphFormat::Colr),
        1,
        "the value shapes as one color-font run"
    );
    let rect = element(&scene, 1).rect();
    let caret = scene
        .caret(node(1))
        .expect("the focused editor exposes a caret");
    assert!(caret.x >= rect.x && caret.right() <= rect.right() + 0.5);
    assert!(caret.height > 0.0 && caret.y >= rect.y - 0.5);
    let selection: Vec<_> = scene
        .decorations()
        .iter()
        .filter(|decoration| {
            decoration.node() == node(1)
                && decoration.kind() == zenui_render::DecorationKind::Selection
        })
        .map(|decoration| decoration.rect())
        .collect();
    assert!(!selection.is_empty(), "the visible selection is painted");
    assert!(
        selection
            .iter()
            .all(|rect| rect.right() <= element(&scene, 1).rect().right() + 0.5)
    );
    assert!(
        selection
            .iter()
            .all(|rect| rect.width > 0.0 && rect.height > 0.0)
    );

    let accessibility = accessibility::build(&snapshot, &scene, "title", true);
    let geometry = accessibility
        .node(node(1))
        .expect("editor node")
        .text_geometry()
        .expect("text geometry");
    assert_eq!(geometry.caret(), characters, "caret stays a value offset");
    assert_eq!(geometry.selection(), Some((1, 3)));
    assert_eq!(geometry.caret_rect(), Some(caret));
    assert_eq!(
        geometry.selection_rects(),
        selection.as_slice(),
        "UIA selection rectangles reuse the painted geometry"
    );
}

#[test]
fn switching_between_color_and_monochrome_changes_only_pixels_and_format() {
    let value = EMOJI.to_owned();
    let snapshot = snapshot(1, vec![text_element(1, 2, &value, None)]);

    let mut color_cache = cache(assets("Colr", &[]));
    let color = build(&mut color_cache, &snapshot, 400.0);
    let mut mono_cache = cache(assets("Mono", &[]));
    let mono = build(&mut mono_cache, &snapshot, 400.0);

    assert_eq!(runs_by_format(&color, 1, ColorGlyphFormat::Colr), 1);
    assert_eq!(runs_by_format(&mono, 1, ColorGlyphFormat::Monochrome), 1);
    assert_ne!(
        element(&color, 1).text(),
        element(&mono, 1).text(),
        "the run identity includes the font's color format"
    );
    // 两个字体共享同一份度量；切换格式不移动元素几何或字形前进。
    assert_eq!(element(&color, 1).rect(), element(&mono, 1).rect());
    let glyph = |scene: &Scene| element(scene, 1).text()[0].glyphs()[0];
    assert_eq!(
        (glyph(&color).x, glyph(&color).advance),
        (glyph(&mono).x, glyph(&mono).advance)
    );
}

#[test]
fn rebuilding_from_the_same_cache_reuses_color_run_identity() {
    let initial = snapshot(1, vec![text_element(1, 2, &format!("A{EMOJI}"), Some(24))]);
    let mut cache = cache(assets("Tuffy", &[(COLR_FAMILY, COLOR_EMOJI_COLR)]));
    let first = build(&mut cache, &initial, 400.0);
    let second = build(&mut cache, &initial, 400.0);
    assert_eq!(
        element(&first, 1).text(),
        element(&second, 1).text(),
        "shaped color runs are deterministic and cached by text, style and size"
    );
    assert_eq!(
        element(&first, 1)
            .text()
            .iter()
            .map(|run| run.color_glyph_format())
            .collect::<Vec<_>>(),
        element(&second, 1)
            .text()
            .iter()
            .map(|run| run.color_glyph_format())
            .collect::<Vec<_>>()
    );

    // 字号是整形缓存身份：同一文本的另一个字号得到不同的字形位置。
    let larger = snapshot(2, vec![text_element(1, 2, &format!("A{EMOJI}"), Some(48))]);
    let scaled = build(&mut cache, &larger, 400.0);
    assert_ne!(
        element(&first, 1)
            .text()
            .last()
            .and_then(|run| run.glyphs().first())
            .map(|glyph| glyph.y),
        element(&scaled, 1)
            .text()
            .last()
            .and_then(|run| run.glyphs().first())
            .map(|glyph| glyph.y),
        "a different font size never reuses the shaped record"
    );
}

#[test]
fn empty_text_never_produces_color_runs_or_panics() {
    let mut cache = cache(assets("Colr", &[]));
    let snapshot = snapshot(1, vec![text_element(1, 2, "", None)]);
    let scene = build(&mut cache, &snapshot, 400.0);
    assert!(element(&scene, 1).text().is_empty());
    assert_eq!(scene.caret(node(1)), None);
    assert_eq!(
        scene.hit_test(Point::new(1.0, 1.0)),
        Some(node(1)),
        "the empty text element keeps its layout box"
    );
}
