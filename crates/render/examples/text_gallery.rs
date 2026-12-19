//! 确定性文本排版 gallery 探针：打印截断、行数限制、装饰、字距与断行的几何。
//!
//! Run with `cargo run -p zenui-render --example text_gallery --locked`.
//! 输出用于检查词表到整形、场景装饰、caret 与辅助功能范围的一致性；它不
//! 打开窗口，也不做像素断言。同一快照分别在 LTR 与 RTL 下构建。

use zenui::prelude::*;
use zenui_render::{DecorationKind, Direction, InteractionPaths, Scene, SceneEnv, Viewport};

const LATIN: &str = "the quick brown fox jumps over the lazy dog";

fn gallery(_: Option<WindowCtx>) -> MountResult<MountPlan> {
    view! {
        <view class="flex flex-col gap-4 p-8">
            <text aria:label="truncate" class="truncate w-24 text-sm">{LATIN}</text>
            <text aria:label="clamp" class="line-clamp-2 w-24 text-sm">{LATIN}</text>
            <text aria:label="underline" class="underline w-24">"underlined"</text>
            <text aria:label="strike" class="line-through w-24">"struck"</text>
            <text aria:label="tracking" class="tracking-wide w-24">"tracking"</text>
            <text aria:label="broken" class="break-all w-24">
                "antidisestablishmentarianism"
            </text>
            <text-input aria:label="edit" class="truncate w-24" value=LATIN />
        </view>
    }
}

fn main() {
    let mut app = Runtime::new();
    app.mount(|| gallery(None)).expect("mount the text gallery");
    app.focus("edit").expect("focus the truncated editor");
    let characters = LATIN.chars().count();
    assert!(
        app.set_caret("edit", characters),
        "place the caret at the value end"
    );
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(320.0, 480.0, 1.0).expect("viewport");
    for (label, direction) in [("ltr", Direction::Ltr), ("rtl", Direction::Rtl)] {
        println!("direction={label}");
        let scene = Scene::build_with(
            &snapshot,
            viewport,
            &SceneEnv::default().with_direction(direction),
            &InteractionPaths::default(),
        )
        .expect("text scene");
        for name in [
            "truncate",
            "clamp",
            "underline",
            "strike",
            "tracking",
            "broken",
        ] {
            report(&snapshot, &scene, name);
        }
        report_editor(&snapshot, &scene);
    }
}

fn report(snapshot: &PresentationSnapshot, scene: &Scene, label: &str) {
    let id = snapshot.find_label(label).expect("gallery element").id();
    let element = scene.node(id).expect("scene element");
    let rect = element.rect();
    let style = element.resolved_style();
    let mut baselines: Vec<f32> = element.text().iter().map(|run| run.baseline()).collect();
    baselines.sort_by(f32::total_cmp);
    baselines.dedup_by(|left, right| (*left - *right).abs() < 0.01);
    let glyphs: Vec<_> = element.text().iter().flat_map(|run| run.glyphs()).collect();
    let right = glyphs
        .iter()
        .map(|glyph| glyph.x + glyph.advance)
        .fold(f32::MIN, f32::max);
    println!(
        "  {label}: rect={}x{}@({}, {}) lines={} glyphs={} right={right:.1} \
         clamp={:?} overflow={:?} wrap={:?} word-break={:?} spacing={:.2} decoration={:?}",
        rect.width,
        rect.height,
        rect.x,
        rect.y,
        baselines.len(),
        glyphs.len(),
        style.line_clamp(),
        style.text_overflow(),
        style.text_wrap(),
        style.word_break(),
        style.letter_spacing(),
        style.text_decoration(),
    );
    for decoration in scene
        .decorations()
        .iter()
        .filter(|decoration| decoration.node() == id)
    {
        let rect = decoration.rect();
        let kind = match decoration.kind() {
            DecorationKind::AccessKey => "access-key",
            DecorationKind::Underline => "underline",
            DecorationKind::Overline => "overline",
            DecorationKind::Strikethrough => "strikethrough",
            DecorationKind::Caret => "caret",
            DecorationKind::Selection => "selection",
            DecorationKind::PreeditUnderline => "preedit-underline",
        };
        println!(
            "    {kind}: {}x{}@({}, {})",
            rect.width, rect.height, rect.x, rect.y
        );
    }
}

fn report_editor(snapshot: &PresentationSnapshot, scene: &Scene) {
    let id = snapshot.find_label("edit").expect("editor").id();
    let element = scene.node(id).expect("scene element");
    let caret = scene.caret(id).expect("focused caret");
    let visible = (0..=LATIN.chars().count())
        .filter(|offset| element.caret_at_value(*offset).is_some())
        .count();
    println!(
        "  edit: caret={}x{}@({}, {}) mapped-offsets={visible}",
        caret.width, caret.height, caret.x, caret.y
    );
}
