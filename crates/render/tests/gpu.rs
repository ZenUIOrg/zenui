#![allow(dead_code, unused_braces)]

use zenui::prelude::*;
use zenui::style::theme::Theme;
use zenui::style::token::{ColorToken, TokenId, TokenValue};
use zenui_demo::*;
use zenui_presentation::{
    NodeRef, PresentationSnapshot, SnapshotElement, SnapshotNode, SnapshotSemantics, SnapshotText,
};
use zenui_render::zenui_gpu::{
    Extent3d, RenderDevice, TextureDescriptor, TextureFormat, TextureId, TextureUsages,
    TextureViewDescriptor,
};
use zenui_render::{
    ColorGlyphFormat, Damage, DecorationKind, FontAsset, GpuContext, GpuRenderer,
    HighContrastColors, IconCommand, IconGlyph, IconPath, IconRegistry, IconShape,
    InteractionPaths, PaintCache, PaintStats, PersistentTarget, PseudoSlot, RenderError,
    RenderPalette, RenderTargetConfig, Scene, SceneCache, SceneElement, SceneEnv, TextAssets,
    Viewport, Visual,
};
use zenui_test_support::{COLOR_EMOJI_CBDT, COLOR_EMOJI_COLR, COLOR_EMOJI_UNSUPPORTED, TUFFY};

/// 测试主题的颜色取值：0/255 分量在 Unorm 与 sRGB 目标下写出相同字节。
///
/// 绘制调色板由 [`test_theme`] 派生；这张表只用于给颜色 token 赋值。
/// selection、caret 与滚动条颜色由主题按文档化的 alpha 派生，不在这里赋值。
const TEST_PALETTE: RenderPalette = RenderPalette {
    background: [0, 0, 255, 255],
    surface: [0, 255, 0, 255],
    control: [255, 0, 0, 255],
    control_hover: [0, 255, 255, 255],
    control_pressed: [255, 0, 255, 255],
    text: [0, 0, 0, 255],
    text_muted: [0, 0, 255, 255],
    text_inverse: [0, 255, 255, 255],
    text_disabled: [128, 128, 128, 255],
    border: [0, 0, 0, 255],
    accent: [255, 255, 0, 255],
    accent_hover: [255, 128, 0, 255],
    accent_pressed: [128, 0, 255, 255],
    danger: [255, 0, 0, 255],
    danger_hover: [128, 0, 0, 255],
    ring: [255, 0, 128, 255],
    ring_border: [0, 128, 128, 255],
    selection: [255, 0, 255, 255],
    caret: [255, 255, 255, 255],
    scrollbar_track: [64, 32, 0, 255],
    scrollbar_thumb: [0, 64, 32, 255],
};

// BGRA byte order.
const BLUE_BGRA: [u8; 4] = [255, 0, 0, 255];
const GREEN_BGRA: [u8; 4] = [0, 255, 0, 255];
const RED_BGRA: [u8; 4] = [0, 0, 255, 255];

/// 调色板的 RGBA 字节在 BGRA 目标上写出的字节序。
fn bgra(rgba: [u8; 4]) -> [u8; 4] {
    [rgba[2], rgba[1], rgba[0], rgba[3]]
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

/// 进程内 GPU 设备串行锁：确保即便未传 `--test-threads=1`，共享上下文复用、独立设备探测与
/// WARP 回退测试也不会并发初始化适配器或干扰 `live_resource_counts` 断言。
fn serial_gpu_guard() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    SERIAL_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// 进程级共享 GPU 上下文租借守卫：复用单一 DX12/wgpu 设备与已编译 PSO；
/// 正常路径下所有渲染器与池在 `Drop` 时归还全部句柄，若某用例中途 panic 且遗留手工创建的
/// 裸设备句柄，后续断言 `LiveResourceCounts::ZERO` 的用例会作为次级失败暴露该泄漏。
struct SharedGpuContext {
    _guard: std::sync::MutexGuard<'static, ()>,
    context: &'static GpuContext,
}

impl std::ops::Deref for SharedGpuContext {
    type Target = GpuContext;

    fn deref(&self) -> &Self::Target {
        self.context
    }
}

/// 独占新建的隔离 GPU 上下文守卫：仍受 `serial_gpu_guard` 保护，供需验证初始上传环容量等
/// 严格依赖全新设备状态的单测使用。
///
/// 字段声明顺序不可调换：Rust 按声明顺序依次 drop，将 `context` 置于 `_guard` 之前可确保
/// 自有 DX12/wgpu 设备在 `SERIAL_LOCK` 释放前完成析构，避免无 `--test-threads=1` 时并发销毁。
struct FreshGpuContext {
    context: GpuContext,
    _guard: std::sync::MutexGuard<'static, ()>,
}

impl std::ops::Deref for FreshGpuContext {
    type Target = GpuContext;

    fn deref(&self) -> &Self::Target {
        &self.context
    }
}

fn context() -> Option<SharedGpuContext> {
    static SHARED_CONTEXT: std::sync::OnceLock<Option<GpuContext>> = std::sync::OnceLock::new();

    let guard = serial_gpu_guard();
    let context = SHARED_CONTEXT
        .get_or_init(|| match GpuContext::new() {
            Ok(context) => Some(context),
            Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
                eprintln!("skipping GPU test: {error}");
                None
            }
            Err(error) => panic!("unexpected GPU context error: {error}"),
        })
        .as_ref()?;
    Some(SharedGpuContext {
        _guard: guard,
        context,
    })
}

fn fresh_context() -> Option<FreshGpuContext> {
    let guard = serial_gpu_guard();
    let context = match GpuContext::new() {
        Ok(context) => context,
        Err(error @ (RenderError::NoAdapter | RenderError::NoDevice { .. })) => {
            eprintln!("skipping GPU test: {error}");
            return None;
        }
        Err(error) => panic!("unexpected GPU context error: {error}"),
    };
    Some(FreshGpuContext {
        context,
        _guard: guard,
    })
}

/// 与 `TEST_PALETTE` 一致的 class token 主题；class 颜色与 intrinsic 视觉
/// 在测试里使用同一组饱和颜色。
fn test_theme() -> Theme {
    let mut theme = Theme::light();
    let mut set = |token, rgba| {
        theme
            .set(TokenId::Color(token), TokenValue::Color(rgba))
            .expect("a color value fits a color token");
    };
    set(ColorToken::Background, TEST_PALETTE.background);
    set(ColorToken::Surface, TEST_PALETTE.surface);
    set(ColorToken::Muted, TEST_PALETTE.control);
    set(ColorToken::MutedHover, TEST_PALETTE.control_hover);
    set(ColorToken::MutedPressed, TEST_PALETTE.control_pressed);
    set(ColorToken::Primary, TEST_PALETTE.accent);
    set(ColorToken::PrimaryHover, TEST_PALETTE.accent_hover);
    set(ColorToken::PrimaryPressed, TEST_PALETTE.accent_pressed);
    set(ColorToken::Foreground, TEST_PALETTE.text);
    set(ColorToken::MutedForeground, TEST_PALETTE.text_muted);
    set(ColorToken::PrimaryForeground, TEST_PALETTE.text_inverse);
    set(ColorToken::DisabledForeground, TEST_PALETTE.text_disabled);
    set(ColorToken::Border, TEST_PALETTE.border);
    set(ColorToken::Destructive, TEST_PALETTE.danger);
    set(ColorToken::DestructiveHover, TEST_PALETTE.danger_hover);
    set(ColorToken::Ring, TEST_PALETTE.ring);
    set(ColorToken::RingBorder, TEST_PALETTE.ring_border);
    theme
}

fn test_env() -> SceneEnv {
    SceneEnv::default().with_theme(test_theme())
}

fn scene(snapshot: &PresentationSnapshot, width: f32, height: f32, scale: f32) -> Scene {
    let viewport = Viewport::new(width, height, scale).expect("viewport");
    Scene::build_with(
        snapshot,
        viewport,
        &test_env(),
        &InteractionPaths::default(),
    )
    .expect("scene")
}

fn by_text(snapshot: &PresentationSnapshot, tag: &str, text: &'static str) -> NodeId {
    snapshot
        .elements()
        .find(|element| element.tag() == tag && element.text() == text)
        .map(SnapshotElement::id)
        .unwrap_or_else(|| panic!("no {tag} with text {text:?}"))
}

fn render(
    context: &GpuContext,
    scene: &Scene,
    format: TextureFormat,
    width: u16,
    height: u16,
) -> Pixels {
    let config = RenderTargetConfig::new(format, width, height).expect("target config");
    let mut renderer = GpuRenderer::new(context, config);
    render_into(context, &mut renderer, scene, format, width, height)
}

fn render_into(
    context: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    format: TextureFormat,
    width: u16,
    height: u16,
) -> Pixels {
    let dev = context.backend_device();
    let texture = dev
        .create_texture(&TextureDescriptor::d2(
            Some("zenui render test target"),
            u32::from(width),
            u32::from(height),
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("create test target texture");
    let view = dev
        .create_texture_view(texture, &TextureViewDescriptor::default())
        .expect("create test target view");
    renderer.render_to_view(scene, view).expect("render scene");
    let pixels = Pixels::read_texture(context, texture, format, width, height);
    dev.destroy_texture_view(view);
    dev.destroy_texture(texture);
    pixels
}

/// 用保留记录编码一帧并读回像素；返回本帧的绘制计数。
fn render_records(
    context: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    paint: &mut PaintCache,
    format: TextureFormat,
    width: u16,
    height: u16,
) -> (Pixels, PaintStats) {
    let dev = context.backend_device();
    let texture = dev
        .create_texture(&TextureDescriptor::d2(
            Some("zenui record render target"),
            u32::from(width),
            u32::from(height),
            format,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        ))
        .expect("create record test texture");
    let view = dev
        .create_texture_view(texture, &TextureViewDescriptor::default())
        .expect("create record test view");
    let stats = renderer
        .render_prepared_to_view(scene, paint, view)
        .expect("render the prepared frame");
    let pixels = Pixels::read_texture(context, texture, format, width, height);
    dev.destroy_texture_view(view);
    dev.destroy_texture(texture);
    (pixels, stats)
}

/// 经持久目标编码一帧并提交至当前设备队列。
fn render_persistent(
    context: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    paint: &mut PaintCache,
    persistent: &mut PersistentTarget,
) -> Result<PaintStats, RenderError> {
    let dev = context.backend_device();
    let mut rec = dev.create_command_recorder(Some("zenui test persistent"));
    let stats =
        renderer.render_prepared_persistent_with_recorder(scene, paint, persistent, &mut rec)?;
    dev.submit(dev.finish_recorder(rec))
        .map_err(|error| RenderError::Render {
            message: error.to_string(),
        })?;
    Ok(stats)
}

struct Pixels {
    data: Vec<u8>,
    row: u32,
    width: u32,
    height: u32,
}

impl Pixels {
    fn read_texture(
        context: &GpuContext,
        texture: TextureId,
        format: TextureFormat,
        width: u16,
        height: u16,
    ) -> Self {
        let rb = context
            .readback_texture(
                texture,
                Extent3d::d2(u32::from(width), u32::from(height)),
                format,
            )
            .expect("readback texture");
        Self {
            data: rb.bytes,
            row: rb.bytes_per_row,
            width: rb.width,
            height: rb.height,
        }
    }

    fn read_persistent(
        context: &GpuContext,
        persistent: &PersistentTarget,
        width: u16,
        height: u16,
    ) -> Self {
        Self::read_texture(
            context,
            persistent.texture_id().expect("persistent texture id"),
            persistent.format().expect("persistent texture format"),
            width,
            height,
        )
    }

    fn at(&self, x: u32, y: u32) -> [u8; 4] {
        assert!(x < self.width);
        let i = (y * self.row + x * 4) as usize;
        self.data[i..i + 4].try_into().expect("four channels")
    }

    /// 与另一帧逐像素比较，返回不同的像素坐标。
    fn differing(&self, other: &Pixels) -> Vec<(u32, u32)> {
        assert_eq!((self.width, self.height), (other.width, other.height));
        let mut positions = Vec::new();
        for y in 0..self.height {
            for x in 0..self.width {
                if self.at(x, y) != other.at(x, y) {
                    positions.push((x, y));
                }
            }
        }
        positions
    }

    fn any_in(&self, rect: RectLike, predicate: impl Fn([u8; 4]) -> bool) -> bool {
        let left = rect.x.floor().max(0.0) as u32;
        let top = rect.y.floor().max(0.0) as u32;
        let right = rect.right().ceil() as u32;
        let bottom = rect.bottom().ceil() as u32;
        (top..bottom.min(self.data.len() as u32 / self.row))
            .any(|y| (left..right.min(self.width)).any(|x| predicate(self.at(x, y))))
    }
}

#[derive(Clone, Copy)]
struct RectLike {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl RectLike {
    fn right(&self) -> f32 {
        self.x + self.width
    }

    fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

impl From<zenui_render::Rect> for RectLike {
    fn from(rect: zenui_render::Rect) -> Self {
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

fn gpu_tw_style_set(classes: &str) -> StyleSet {
    use std::convert::Infallible;
    use zenui::style::cascade::{CapabilityMatrix, Compose, ComposeInput, Sheet};
    let trimmed = classes.trim();
    if trimmed.is_empty() {
        return StyleSet::EMPTY;
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let mut ds = zenui_tailwind::utility::DesignSystem::zenui();
    let lowered = ds
        .lower_candidates_with_defaults(&tokens, CapabilityMatrix::CURRENT)
        .unwrap_or_else(|err| panic!("invalid Tailwind classes {trimmed:?}: {err}"));
    assert!(
        lowered.unknown.is_empty(),
        "unknown Tailwind classes in {trimmed:?}: {:?}",
        lowered.unknown
    );
    let sheet =
        Sheet::try_intern_lowered_class_with(&tokens, || Ok::<_, Infallible>(lowered.sheet))
            .expect("infallible")
            .expect("intern tailwind sheet");
    Compose::run(ComposeInput::new().with_caller(sheet)).expect("compose tailwind style set")
}

fn gpu_inline_css(css: &str) -> Vec<zenui::style::cascade::InlineDecl> {
    zenui::style::cascade::InlineDecl::parse_css(
        css,
        zenui::style::cascade::CapabilityMatrix::CURRENT,
    )
    .unwrap_or_else(|err| panic!("invalid inline CSS {css:?}: {err}"))
}

/// 一个顶层 `text` 元素；宽度固定为 90 逻辑点，内容是一段会溢出的拉丁文本。
fn overflowing_text_snapshot(class: &'static str) -> (PresentationSnapshot, NodeId) {
    let id = NodeId::mint(1, NodeRef::new(1, 1).expect("a nonzero generation"));
    let text_key =
        NodeId::mint(1, NodeRef::new(2, 1).expect("a nonzero generation")).presentation_key();
    let text = SnapshotNode::Element(
        SnapshotElement::new(
            id,
            "text",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(
                text_key,
                String::from("the quick brown fox jumps over the lazy dog"),
            ))],
        )
        .with_style_set(gpu_tw_style_set(class))
        .with_inline_decls(gpu_inline_css("width: 90px")),
    );
    let snapshot = PresentationSnapshot::new(vec![text], None, Appearance::Light, Vec::new(), 1);
    (snapshot, id)
}

#[test]
fn truncated_text_and_its_decoration_stay_inside_the_box() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    let (snapshot, id) = overflowing_text_snapshot("truncate underline");
    let truncated_scene = scene(&snapshot, 240.0, 90.0, 1.0);
    let pixels = render(&context, &truncated_scene, format, 240, 90);
    let rect = truncated_scene.node(id).expect("scene text").rect();
    let background = pixels.at(235, 85);
    let overflow = RectLike {
        x: rect.right() + 2.0,
        y: rect.y,
        width: 240.0 - rect.right() - 3.0,
        height: 40.0,
    };
    assert!(
        !pixels.any_in(overflow, |pixel| pixel != background),
        "truncated glyphs never paint past the text box"
    );
    let underline = truncated_scene
        .decorations()
        .iter()
        .find(|decoration| {
            decoration.node() == id && decoration.kind() == DecorationKind::Underline
        })
        .expect("underline geometry")
        .rect();
    assert!(
        pixels.any_in(underline.into(), |pixel| pixel != background),
        "the underline paints at its scene geometry"
    );

    // 相同的文本在不换行、无省略号时确实溢出盒外；这条对照证明上面的
    // 像素断言衡量的是截断，而不是字体没有绘制。
    let (plain_snapshot, plain_id) = overflowing_text_snapshot("whitespace-nowrap underline");
    let plain_scene = scene(&plain_snapshot, 240.0, 90.0, 1.0);
    let plain_pixels = render(&context, &plain_scene, format, 240, 90);
    let plain_rect = plain_scene.node(plain_id).expect("scene text").rect();
    assert!(
        plain_pixels.any_in(
            RectLike {
                x: plain_rect.right() + 2.0,
                y: plain_rect.y,
                width: 240.0 - plain_rect.right() - 3.0,
                height: 40.0,
            },
            |pixel| pixel != background,
        ),
        "without the ellipsis policy the same text overflows"
    );
}

#[test]
fn resizing_the_renderer_draws_the_new_target_size() {
    let Some(context) = context() else {
        return;
    };
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let format = TextureFormat::Bgra8Unorm;
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 320, 200).expect("target config"),
    );

    for (width, height) in [(200_u16, 120_u16), (360, 240)] {
        renderer.resize(RenderTargetConfig::new(format, width, height).expect("resized config"));
        let scene = scene(&snapshot, f32::from(width), f32::from(height), 1.0);
        let pixels = render_into(&context, &mut renderer, &scene, format, width, height);
        assert_eq!(
            pixels.at(4, 4),
            BLUE_BGRA,
            "the resized renderer fills {width}x{height} with the window canvas background"
        );
    }
}

#[test]
fn a_known_color_scene_renders_expected_pixels() {
    let Some(context) = context() else {
        return;
    };
    let mut app = runtime();
    add(&mut app, "Alpha");
    app.input("Edit Alpha", "Alpha").expect("seed the editor");
    app.focus("Edit Alpha").expect("focus");
    assert!(app.set_caret("Edit Alpha", 2), "place the caret");
    let snapshot = app.presentation().expect("snapshot");
    // 256 宽时工具栏换行，视口需要相应增高，行内编辑器才在可见区域内。
    let scene = scene(&snapshot, 256.0, 420.0, 1.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 256, 420);

    assert_eq!(
        pixels.at(4, 4),
        BLUE_BGRA,
        "transparent root view shows the window canvas background"
    );

    let all = scene
        .node(by_text(&snapshot, "button", "All"))
        .expect("scene button")
        .rect();
    assert_eq!(
        pixels.at((all.x + 4.0) as u32, (all.y + all.height / 2.0) as u32),
        [0, 255, 255, 255],
        "the pressed filter uses the accent color"
    );
    let active = scene
        .node(by_text(&snapshot, "button", "Active"))
        .expect("scene button")
        .rect();
    assert_eq!(
        pixels.at(
            (active.x + 4.0) as u32,
            (active.y + active.height / 2.0) as u32
        ),
        RED_BGRA,
        "button control color"
    );

    let text = scene
        .node(by_text(&snapshot, "text", "1 remaining"))
        .expect("scene text");
    let glyph = text
        .text()
        .iter()
        .flat_map(|run| run.glyphs())
        .next()
        .expect("a shaped glyph");
    let probe = RectLike {
        x: glyph.x,
        y: glyph.y - 10.0,
        width: glyph.advance.max(2.0),
        height: 12.0,
    };
    assert!(
        pixels.any_in(probe, |pixel| pixel != GREEN_BGRA),
        "glyph ink appears at the expected position"
    );

    let editor = snapshot.find_label("Edit Alpha").expect("editor").id();
    let caret = scene.caret(editor).expect("caret");
    let caret_bgra = bgra(scene.palette().caret);
    let control_bgra = bgra(scene.palette().control);
    let distance = |pixel: [u8; 4], target: [u8; 4]| -> u32 {
        pixel[..3]
            .iter()
            .zip(&target[..3])
            .map(|(left, right)| u32::from(left.abs_diff(*right)))
            .sum()
    };
    assert!(
        pixels.any_in(caret.into(), |pixel| {
            distance(pixel, caret_bgra) < distance(pixel, control_bgra)
        }),
        "pixels at the caret geometry lean toward the theme caret color: {caret:?}"
    );
}

#[test]
fn class_paint_renders_background_text_border_radius_and_opacity() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="bg-surface rounded-lg" style:height={once(px(200.0))}>
                <button class="bg-primary rounded-md">"Accent"</button>
                <button class="bg-muted border border-primary">"Border"</button>
                <button class="bg-muted opacity-50 rounded-lg">"Faded"</button>
                <text class="text-muted-foreground">"Muted"</text>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = scene(&snapshot, 200.0, 200.0, 1.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);

    assert_eq!(
        pixels.at(0, 199),
        BLUE_BGRA,
        "a rounded root corner leaves the clear color visible"
    );
    assert_eq!(
        pixels.at(100, 190),
        GREEN_BGRA,
        "bg-surface paints the root between its children"
    );

    let accent = scene
        .node(by_text(&snapshot, "button", "Accent"))
        .expect("accent button")
        .rect();
    assert_eq!(
        pixels.at(
            (accent.x + 6.0) as u32,
            (accent.y + accent.height / 2.0) as u32
        ),
        [0, 255, 255, 255],
        "bg-accent overrides the intrinsic control background"
    );
    let border = scene
        .node(by_text(&snapshot, "button", "Border"))
        .expect("border button")
        .rect();
    assert_eq!(
        pixels.at(
            (border.x + 6.0) as u32,
            (border.y + border.height / 2.0) as u32
        ),
        RED_BGRA,
        "bg-control keeps the control body"
    );
    let border_probe = RectLike {
        x: border.x - 1.0,
        y: border.y + 4.0,
        width: 3.0,
        height: border.height - 8.0,
    };
    assert!(
        pixels.any_in(border_probe, |pixel| {
            pixel[1] > 100 && pixel[2] > 100 && pixel[0] < 80
        }),
        "border-accent strokes the button edge"
    );

    let faded = scene
        .node(by_text(&snapshot, "button", "Faded"))
        .expect("faded button")
        .rect();
    let center = pixels.at(
        (faded.x + 6.0) as u32,
        (faded.y + faded.height / 2.0) as u32,
    );
    assert!(
        (90..=170).contains(&center[1]) && (90..=170).contains(&center[2]) && center[0] < 40,
        "opacity-50 blends the control over the surface: {center:?}"
    );
    assert_eq!(
        pixels.at((faded.x + 1.0) as u32, (faded.y + 1.0) as u32),
        GREEN_BGRA,
        "rounded-lg keeps the button corner unpainted"
    );

    let muted = scene
        .node(by_text(&snapshot, "text", "Muted"))
        .expect("muted text");
    let glyph = muted
        .text()
        .iter()
        .flat_map(|run| run.glyphs())
        .next()
        .expect("a shaped glyph");
    let probe = RectLike {
        x: glyph.x,
        y: glyph.y - 10.0,
        width: glyph.advance.max(2.0),
        height: 12.0,
    };
    assert!(
        pixels.any_in(probe, |pixel| pixel[0] > 150
            && pixel[1] < 100
            && pixel[2] < 100),
        "text-muted paints glyph ink in the muted color"
    );
}

#[test]
fn side_borders_border_style_and_full_radius_paint() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex-col">
                <view
                    aria:label="sides"
                    class="bg-muted border-t-2 border-l"
                    style:width={once(px(80.0))}
                    style:height={once(px(40.0))}
                />
                <view
                    aria:label="none"
                    class="bg-muted border-2 border-none"
                    style:width={once(px(80.0))}
                    style:height={once(px(40.0))}
                />
                <view
                    aria:label="pill"
                    class="bg-muted rounded-full"
                    style:width={once(px(80.0))}
                    style:height={once(px(40.0))}
                />
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = scene(&snapshot, 120.0, 160.0, 1.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 120, 160);
    let rect = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
            .rect()
    };

    let sides = rect("sides");
    let top = pixels.at((sides.x + 40.0) as u32, (sides.y + 1.0) as u32);
    let left = pixels.at(sides.x as u32, (sides.y + 20.0) as u32);
    let bottom = pixels.at((sides.x + 40.0) as u32, (sides.y + 39.0) as u32);
    assert_eq!(top, [0, 0, 0, 255], "border-t-2 paints the top edge");
    assert_eq!(left, [0, 0, 0, 255], "border-l paints the left edge");
    assert_eq!(
        bottom, RED_BGRA,
        "an undeclared side keeps the intrinsic width (zero for a container)"
    );

    let none = rect("none");
    assert_eq!(
        pixels.at((none.x + 1.0) as u32, (none.y + 1.0) as u32),
        RED_BGRA,
        "border-none suppresses every border edge"
    );

    let pill = rect("pill");
    assert_eq!(
        pixels.at((pill.x + 1.0) as u32, (pill.y + 1.0) as u32),
        BLUE_BGRA,
        "rounded-full clips the box corner back to the transparent canvas"
    );
    assert_eq!(
        pixels.at((pill.x + 40.0) as u32, (pill.y + 20.0) as u32),
        RED_BGRA,
        "the pill center stays filled"
    );
}

#[test]
fn text_classes_render_at_both_scales_without_clipping() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="bg-surface" style:height={once(px(60.0))}>
                <text aria:label="large" class="text-lg">"Large"</text>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");

    for scale in [1.0_f32, 1.5] {
        let width = (120.0 * scale) as u16;
        let height = (60.0 * scale) as u16;
        let scene = scene(&snapshot, 120.0, 60.0, scale);
        let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, width, height);
        let text = scene
            .node(snapshot.find_label("large").expect("text").id())
            .expect("text");
        assert_eq!(text.text()[0].font_size(), 18.0, "layout stays logical");
        let rect = text.rect();
        let physical = RectLike {
            x: rect.x * scale,
            y: rect.y * scale,
            width: rect.width * scale,
            height: rect.height * scale,
        };
        assert!(
            pixels.any_in(
                RectLike {
                    x: physical.x,
                    y: physical.y,
                    width: physical.width,
                    height: physical.height,
                },
                |pixel| pixel != GREEN_BGRA
            ),
            "glyph ink appears inside the 16-point box at {scale}x"
        );
        let below = physical.bottom() + 2.0;
        assert!(
            below < f32::from(height),
            "the fixture leaves room below the box"
        );
        assert_eq!(
            pixels.at((physical.x + 2.0) as u32, below as u32),
            GREEN_BGRA,
            "no ink leaks below the text box at {scale}x"
        );
        let right = physical.x + physical.width + 2.0;
        if right < f32::from(width) {
            assert_eq!(
                pixels.at(right as u32, (physical.y + 2.0) as u32),
                GREEN_BGRA,
                "no ink leaks right of the text box at {scale}x"
            );
        }
    }
}

#[test]
fn hovering_and_pressing_a_control_change_its_pixels() {
    let Some(context) = context() else {
        return;
    };
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let id = by_text(&snapshot, "button", "Reverse");
    let viewport = || Viewport::new(256.0, 256.0, 1.0).expect("viewport");
    let plain = Scene::build_with(
        &snapshot,
        viewport(),
        &test_env(),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    let hovered = Scene::build_with(
        &snapshot,
        viewport(),
        &test_env().with_hovered(Some(id)),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    let pressed = Scene::build_with(
        &snapshot,
        viewport(),
        &test_env().with_hovered(Some(id)).with_pressed(Some(id)),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");
    assert!(
        hovered.node(id).expect("button").hovered(),
        "hover reaches the scene"
    );
    assert!(
        pressed.node(id).expect("button").pointer_pressed(),
        "press reaches the scene"
    );
    let rect = plain.node(id).expect("button").rect();
    let center = ((rect.x + 6.0) as u32, (rect.y + 6.0) as u32);
    let format = TextureFormat::Bgra8Unorm;
    let base = render(&context, &plain, format, 256, 256);
    let hover = render(&context, &hovered, format, 256, 256);
    let down = render(&context, &pressed, format, 256, 256);
    assert_ne!(
        base.at(center.0, center.1),
        hover.at(center.0, center.1),
        "hover paints the control with its hover color"
    );
    assert_ne!(
        hover.at(center.0, center.1),
        down.at(center.0, center.1),
        "pressed paints the control with its pressed color"
    );
}

#[test]
fn the_dark_palette_paints_dark_surfaces() {
    let Some(context) = context() else {
        return;
    };
    let app = runtime();
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(128.0, 128.0, 1.0).expect("viewport");
    let paths = InteractionPaths::default();
    let light_scene = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_theme(Theme::light()),
        &paths,
    )
    .expect("light scene");
    let dark_scene = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_theme(Theme::dark()),
        &paths,
    )
    .expect("dark scene");
    let format = TextureFormat::Bgra8Unorm;
    let light = render(&context, &light_scene, format, 128, 128);
    let dark = render(&context, &dark_scene, format, 128, 128);
    assert!(
        light.at(4, 4)[..3].iter().all(|channel| *channel > 200),
        "the light surface is near white"
    );
    assert!(
        dark.at(4, 4)[..3].iter().all(|channel| *channel < 60),
        "the dark surface is near black"
    );
}

#[test]
fn both_bgra_formats_render_the_same_primary_colors() {
    let Some(context) = context() else {
        return;
    };
    let mut app = runtime();
    add(&mut app, "Alpha");
    let snapshot = app.presentation().expect("snapshot");
    let scene = scene(&snapshot, 256.0, 256.0, 1.0);
    let unorm = render(&context, &scene, TextureFormat::Bgra8Unorm, 256, 256);
    let srgb = render(&context, &scene, TextureFormat::Bgra8UnormSrgb, 256, 256);

    let all = scene
        .node(by_text(&snapshot, "button", "All"))
        .expect("scene button")
        .rect();
    for (x, y) in [
        (4, 4),
        ((all.x + 4.0) as u32, (all.y + all.height / 2.0) as u32),
    ] {
        assert_eq!(unorm.at(x, y), srgb.at(x, y), "pixel {x},{y}");
    }
    assert_eq!(unorm.at(4, 4), BLUE_BGRA);
    assert_eq!(srgb.at(4, 4), BLUE_BGRA);
}

#[test]
fn window_scale_changes_physical_pixels_not_layout() {
    let Some(context) = context() else {
        return;
    };
    let mut app = runtime();
    add(&mut app, "Alpha");
    let snapshot = app.presentation().expect("snapshot");
    let logical = scene(&snapshot, 128.0, 128.0, 1.0);
    let scaled = scene(&snapshot, 128.0, 128.0, 2.0);

    let logical_ids: Vec<NodeId> = logical.elements().iter().map(SceneElement::id).collect();
    let scaled_ids: Vec<NodeId> = scaled.elements().iter().map(SceneElement::id).collect();
    assert_eq!(logical_ids, scaled_ids);
    for (a, b) in logical.elements().iter().zip(scaled.elements()) {
        assert_eq!(a.rect(), b.rect(), "layout stays logical across scale");
    }

    let one = render(&context, &logical, TextureFormat::Bgra8Unorm, 128, 128);
    let two = render(&context, &scaled, TextureFormat::Bgra8Unorm, 256, 256);
    assert_eq!(one.at(4, 4), BLUE_BGRA);
    assert_eq!(two.at(8, 8), BLUE_BGRA);
    assert_eq!(
        two.at(8, 240),
        BLUE_BGRA,
        "logical (4, 120) lands on physical (8, 240)"
    );
    assert_eq!(one.at(4, 120), BLUE_BGRA);
    assert_eq!(one.at(4, 120), two.at(8, 240));
    assert_eq!(scaled.viewport().scale(), 2.0);
    assert_eq!(logical.viewport().scale(), 1.0);
}

fn tall_runtime(rows: usize) -> Runtime {
    let mut app = runtime();
    for index in 0..rows {
        add(&mut app, &format!("Task {index}"));
    }
    app
}

#[test]
fn the_scrollbar_thumb_paints_at_top_middle_and_bottom_at_both_scales() {
    let Some(context) = context() else {
        return;
    };
    let app = tall_runtime(500);
    let snapshot = app.presentation().expect("snapshot");
    for (scale, width, height) in [(1.0_f32, 900_u16, 700_u16), (1.5, 1350, 1050)] {
        let viewport = Viewport::new(900.0, 700.0, scale).expect("viewport");
        let top = Scene::build(&snapshot, viewport).expect("top scene");
        let max = top.max_scroll_offset();
        assert!(max > 0, "500 rows overflow the viewport");
        for offset in [0, max / 2, max] {
            let scene = Scene::build_with(
                &snapshot,
                viewport,
                &test_env().with_scroll_offset(offset),
                &zenui_render::InteractionPaths::default(),
            )
            .expect("scene");
            let bar = scene.scrollbar().expect("scrollbar");
            let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, width, height);
            let thumb = bar.thumb();
            let track = bar.track();
            let center_x = ((thumb.x + thumb.width / 2.0) * scale).round() as u32;
            let thumb_y = ((thumb.y + thumb.height / 2.0) * scale).round() as u32;
            let thumb_pixel = pixels.at(center_x, thumb_y);
            assert_ne!(
                thumb_pixel, GREEN_BGRA,
                "scale {scale} offset {offset}: the thumb covers the surface"
            );
            let track_y = if thumb.y <= track.y + 0.5 {
                (thumb.bottom() + 2.0) * scale
            } else {
                (track.y + 2.0) * scale
            }
            .round() as u32;
            let track_pixel = pixels.at(center_x, track_y);
            assert_ne!(
                track_pixel, GREEN_BGRA,
                "scale {scale} offset {offset}: the exposed track covers the surface"
            );
            // 轨道是前景色 28 alpha，thumb 是次要前景色 190 alpha；两者都
            // 由主题派生，在画面上必须不同。
            assert_ne!(
                thumb_pixel, track_pixel,
                "scale {scale} offset {offset}: the thumb and track use different theme colors"
            );
            if offset == 0 {
                assert!(
                    (thumb.y - track.y).abs() < 0.001,
                    "the top offset pins the thumb to the track top"
                );
            } else if offset == max {
                assert!(
                    (thumb.bottom() - track.bottom()).abs() < 0.001,
                    "the maximum offset pins the thumb to the track bottom"
                );
            }
        }
    }
}

#[test]
fn fitting_content_paints_no_scrollbar() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| view! { <view style:height={once(px(700.0))} /> })
        .expect("mount short content");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
    let scene = Scene::build(&snapshot, viewport).expect("scene");
    assert_eq!(scene.scrollbar(), None);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 900, 700);
    let canvas_bgra = bgra(scene.palette().background);
    assert!(
        !pixels.any_in(
            zenui_render::Rect::new(880.0, 0.0, 20.0, 700.0).into(),
            |pixel| pixel != canvas_bgra
        ),
        "content that fits neither paints a thumb nor a track"
    );
}

#[test]
fn unsupported_formats_and_sizes_are_explicit_errors() {
    assert!(matches!(
        RenderTargetConfig::new(TextureFormat::Rgba8Unorm, 16, 16),
        Err(RenderError::UnsupportedFormat {
            format: TextureFormat::Rgba8Unorm
        })
    ));
    assert!(matches!(
        RenderTargetConfig::new(TextureFormat::Bgra8Unorm, 0, 16),
        Err(RenderError::InvalidTargetSize {
            width: 0,
            height: 16
        })
    ));
}

#[test]
fn non_srgb_targets_keep_palette_bytes_and_srgb_targets_encode_them() {
    let Some(context) = context() else {
        return;
    };
    let mut theme = test_theme();
    theme
        .set(
            TokenId::Color(ColorToken::Background),
            TokenValue::Color([128, 128, 128, 255]),
        )
        .expect("a color value fits a color token");
    let mut app = runtime();
    add(&mut app, "Alpha");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(128.0, 128.0, 1.0).expect("viewport");
    let scene = Scene::build_with(
        &snapshot,
        viewport,
        &SceneEnv::default().with_theme(theme),
        &zenui_render::InteractionPaths::default(),
    )
    .expect("scene");

    let unorm = render(&context, &scene, TextureFormat::Bgra8Unorm, 128, 128);
    assert_eq!(
        unorm.at(4, 4),
        [128, 128, 128, 255],
        "a non-sRGB view keeps sRGB palette bytes unchanged"
    );

    let srgb = render(&context, &scene, TextureFormat::Bgra8UnormSrgb, 128, 128);
    let red = srgb.at(4, 4)[2];
    assert!(
        (180..=195).contains(&red),
        "an sRGB view applies another transfer encode to the paint value: {red}"
    );
}

#[test]
fn an_unusable_adapter_is_an_explicit_error() {
    let _guard = serial_gpu_guard();
    match GpuContext::new() {
        Ok(_) => {}
        Err(RenderError::NoAdapter | RenderError::NoDevice { .. }) => {}
        Err(error) => panic!("unexpected GPU context error: {error}"),
    }
}

/// damage 的保守覆盖断言：两帧之间所有变化的像素都必须落在 damage 并集内。
fn assert_changed_within_damage(previous: &Pixels, current: &Pixels, damage: &Damage) {
    for (x, y) in previous.differing(current) {
        let pixel = zenui_render::Rect::new(x as f32, y as f32, 1.0, 1.0);
        assert!(
            damage.intersects(pixel),
            "pixel ({x}, {y}) changed outside damage {:?}",
            damage.rects()
        );
    }
}

/// 一帧的保留记录渲染；`fresh` 用一次性缓存得到同一场景的整帧参考。
fn render_pair(
    context: &GpuContext,
    renderer: &mut GpuRenderer,
    scene: &Scene,
    paint: &mut PaintCache,
    format: TextureFormat,
    width: u16,
    height: u16,
) -> (Pixels, PaintStats, Pixels) {
    let (partial, stats) = render_records(context, renderer, scene, paint, format, width, height);
    paint.commit();
    let mut fresh = PaintCache::new();
    let (full, fresh_stats) =
        render_records(context, renderer, scene, &mut fresh, format, width, height);
    assert!(
        fresh_stats.full_rebuild(),
        "a fresh record cache always rebuilds the whole frame"
    );
    assert_eq!(
        partial.differing(&full),
        Vec::new(),
        "the partial record repaint equals a full record repaint"
    );
    (partial, stats, full)
}

#[test]
fn partial_record_repaints_match_full_repaints_for_text_and_insertion() {
    let Some(context) = context() else {
        return;
    };
    for format in [TextureFormat::Bgra8Unorm, TextureFormat::Bgra8UnormSrgb] {
        let mut app = runtime();
        app.focus("What needs to be done?")
            .expect("focus the draft");
        let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
        let env = test_env();
        let paths = InteractionPaths::default();
        let mut layout = SceneCache::new();
        let mut paint = PaintCache::new();
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(format, 900, 700).expect("target config"),
        );

        let update = app.presentation_update().expect("the first update");
        let first = Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            viewport,
            &env,
            &paths,
            &mut layout,
        )
        .expect("the first scene");
        let (first_pixels, first_stats, _) = render_pair(
            &context,
            &mut renderer,
            &first,
            &mut paint,
            format,
            900,
            700,
        );
        assert!(
            first_stats.full_rebuild(),
            "the first frame is a full fallback"
        );

        // 插入一行：旧/新元素、被推挤的兄弟都进入 damage。
        add(&mut app, "Alpha");
        let update = app.presentation_update().expect("the insertion update");
        let inserted = Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            viewport,
            &env,
            &paths,
            &mut layout,
        )
        .expect("the inserted scene");
        let (insert_pixels, insert_stats, _) = render_pair(
            &context,
            &mut renderer,
            &inserted,
            &mut paint,
            format,
            900,
            700,
        );
        assert!(!insert_stats.full_rebuild(), "an insertion stays partial");
        assert!(insert_stats.elements_rebuilt() > 0);
        assert_changed_within_damage(&first_pixels, &insert_pixels, insert_stats.damage());

        // 局部文本编辑：编辑器记录重建，其余记录复用。
        app.input("What needs to be done?", "typed")
            .expect("type into the draft");
        let update = app.presentation_update().expect("the edit update");
        let edited = Scene::build_cached_with_delta(
            update.snapshot(),
            update.delta(),
            viewport,
            &env,
            &paths,
            &mut layout,
        )
        .expect("the edited scene");
        let (edit_pixels, edit_stats, _) = render_pair(
            &context,
            &mut renderer,
            &edited,
            &mut paint,
            format,
            900,
            700,
        );
        assert!(!edit_stats.full_rebuild());
        assert!(edit_stats.elements_rebuilt() >= 1);
        assert!(
            edit_stats.elements_rebuilt() <= 4,
            "only the editor and its ancestors rebuild, got {}",
            edit_stats.elements_rebuilt()
        );
        assert_changed_within_damage(&insert_pixels, &edit_pixels, edit_stats.damage());
    }
}

#[test]
fn partial_record_repaints_match_full_repaints_for_scroll_and_caret() {
    let Some(context) = context() else {
        return;
    };
    for format in [TextureFormat::Bgra8Unorm, TextureFormat::Bgra8UnormSrgb] {
        let mut app = tall_runtime(60);
        app.focus("What needs to be done?")
            .expect("focus the draft");
        let viewport = Viewport::new(900.0, 700.0, 1.0).expect("viewport");
        let paths = InteractionPaths::default();
        let mut layout = SceneCache::new();
        let mut paint = PaintCache::new();
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(format, 900, 700).expect("target config"),
        );
        let update = app.presentation_update().expect("the update");
        let snapshot = update.snapshot().clone();
        let visible = Scene::build_cached(&snapshot, viewport, &test_env(), &paths, &mut layout)
            .expect("the first scene");
        let (visible_pixels, visible_stats, _) = render_pair(
            &context,
            &mut renderer,
            &visible,
            &mut paint,
            format,
            900,
            700,
        );
        assert!(visible_stats.full_rebuild());
        assert!(visible.scrollbar().is_some(), "the content overflows");

        // caret 闪烁：只有 caret 矩形进入 damage，记录不重建。
        let mut hidden = Scene::build_cached(&snapshot, viewport, &test_env(), &paths, &mut layout)
            .expect("the same scene");
        hidden.set_caret_visible(false);
        let (hidden_pixels, hidden_stats, _) = render_pair(
            &context,
            &mut renderer,
            &hidden,
            &mut paint,
            format,
            900,
            700,
        );
        assert!(!hidden_stats.full_rebuild());
        assert_eq!(
            hidden_stats.elements_rebuilt(),
            0,
            "caret visibility is a draw-time switch"
        );
        assert!(
            hidden_stats.damage_area() < 900 * 700,
            "the blink damages only the caret"
        );
        assert_changed_within_damage(&visible_pixels, &hidden_pixels, hidden_stats.damage());

        // 滚动：记录在内容坐标里复用，damage 覆盖整个视口。
        let mut scrolled = Scene::build_cached(
            &snapshot,
            viewport,
            &test_env().with_scroll_offset(37),
            &paths,
            &mut layout,
        )
        .expect("the scrolled scene");
        scrolled.set_caret_visible(true);
        let (scroll_pixels, scroll_stats, _) = render_pair(
            &context,
            &mut renderer,
            &scrolled,
            &mut paint,
            format,
            900,
            700,
        );
        assert!(!scroll_stats.full_rebuild());
        assert_eq!(scroll_stats.damage_area(), 900 * 700);
        assert!(
            scroll_stats.elements_rebuilt() < visible.elements().len() as u64,
            "scrolling reuses unchanged records, rebuilt {}",
            scroll_stats.elements_rebuilt()
        );
        assert_changed_within_damage(&hidden_pixels, &scroll_pixels, scroll_stats.damage());
    }
}

fn icon_glyph_node(slot: u32, glyph: IconGlyph, classes: &'static str) -> SnapshotNode {
    SnapshotNode::Element(
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation")),
            "icon",
            vec![SnapshotAttr::new("glyph", SnapshotValue::Icon(glyph))],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(gpu_tw_style_set(classes)),
    )
}

fn icon_node(slot: u32, name: &str, classes: &'static str) -> SnapshotNode {
    SnapshotNode::Element(
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(slot, 1).expect("a nonzero generation")),
            "icon",
            vec![SnapshotAttr::new(
                "name",
                SnapshotValue::text(name.to_owned()),
            )],
            None,
            SnapshotSemantics::default(),
            Vec::new(),
        )
        .with_style_set(gpu_tw_style_set(classes)),
    )
}

fn icon_snapshot(
    children: Vec<SnapshotNode>,
    classes: &'static str,
    revision: u64,
) -> PresentationSnapshot {
    let root = SnapshotNode::Element(
        SnapshotElement::new(
            NodeId::mint(1, NodeRef::new(1, 1).expect("a nonzero generation")),
            "view",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            children,
        )
        .with_style_set(gpu_tw_style_set(classes)),
    );
    PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), revision)
}

/// 每个图标内容盒内至少有一个像素与容器底色不同，且图标元素总数严格匹配预期。
fn assert_each_icon_drew_a_glyph(
    scene: &Scene,
    pixels: &Pixels,
    backdrop: [u8; 4],
    expected_icons: usize,
) {
    let mut icons = 0;
    for element in scene.elements() {
        if element.visual() != Visual::Icon {
            continue;
        }
        icons += 1;
        let rect = element.rect();
        let mut lit = 0;
        for y in rect.y as u32..(rect.y + rect.height) as u32 {
            for x in rect.x as u32..(rect.x + rect.width) as u32 {
                if pixels.at(x, y) != backdrop {
                    lit += 1;
                }
            }
        }
        assert!(
            lit > 0,
            "{:?} at {rect:?} left no pixels on the canvas",
            element.id()
        );
    }
    assert_eq!(
        icons, expected_icons,
        "the scene must emit all expected icon elements"
    );
}

#[test]
fn icon_leaves_render_builtin_and_registered_glyphs() {
    let Some(context) = context() else {
        return;
    };
    const GLYPHS: &[IconGlyph] = &[
        zenui_icons_lucide::ARROW_DOWN,
        zenui_icons_lucide::ARROW_LEFT,
        zenui_icons_lucide::ARROW_RIGHT,
        zenui_icons_lucide::ARROW_UP_RIGHT,
        zenui_icons_lucide::BOLD,
        zenui_icons_lucide::CHECK,
        zenui_icons_lucide::CHEVRON_DOWN,
        zenui_icons_lucide::CHEVRON_LEFT,
        zenui_icons_lucide::CHEVRON_RIGHT,
        zenui_icons_lucide::CHEVRON_UP,
        zenui_icons_lucide::CIRCLE_ALERT,
        zenui_icons_lucide::CIRCLE_CHECK,
        zenui_icons_lucide::COPY,
        zenui_icons_lucide::EXTERNAL_LINK,
        zenui_icons_lucide::FOLDER,
        zenui_icons_lucide::GRIP_VERTICAL,
        zenui_icons_lucide::INFO,
        zenui_icons_lucide::LOADER,
        zenui_icons_lucide::LOADER_2,
        zenui_icons_lucide::MENU,
        zenui_icons_lucide::MINUS,
        zenui_icons_lucide::MORE_HORIZONTAL,
        zenui_icons_lucide::MORE_VERTICAL,
        zenui_icons_lucide::OCTAGON_X,
        zenui_icons_lucide::PANEL_LEFT,
        zenui_icons_lucide::PLUS,
        zenui_icons_lucide::SEARCH,
        zenui_icons_lucide::SEND,
        zenui_icons_lucide::SHIELD,
        zenui_icons_lucide::STAR,
        zenui_icons_lucide::TRIANGLE_ALERT,
        zenui_icons_lucide::X,
    ];
    let mut children: Vec<SnapshotNode> = GLYPHS
        .iter()
        .enumerate()
        .map(|(index, &glyph)| icon_glyph_node(10 + index as u32, glyph, "w-6 h-6"))
        .collect();
    let custom_slot = 10 + children.len() as u32;
    children.push(icon_node(custom_slot, "app-mark", "w-6 h-6"));
    let total = children.len();
    let cols = 12usize;
    let rows = total.div_ceil(cols);
    let width = (cols * 28 + 16) as u16;
    let height = (rows * 28 + 16) as u16;
    let snapshot = icon_snapshot(children, "flex flex-row flex-wrap gap-1", 1);
    let mark = IconShape::new([IconPath::filled([
        IconCommand::move_to(4.0, 4.0),
        IconCommand::line_to(20.0, 4.0),
        IconCommand::line_to(12.0, 20.0),
        IconCommand::Close,
    ])]);
    let env = test_env().with_icons(IconRegistry::new().with("app-mark", mark));
    let viewport = Viewport::new(width as f32, height as f32, 1.0).expect("viewport");
    let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
        .expect("icon grid scene");
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, width, height);
    // 根 view 是容器，铺 TEST_PALETTE.surface（绿色）；图标是黑色描边。
    assert_each_icon_drew_a_glyph(&scene, &pixels, GREEN_BGRA, total);
}

#[test]
fn tailwind_rtl_scale_x_mirrors_directional_lucide_icons_on_gpu() {
    let Some(context) = context() else {
        return;
    };
    let viewport = Viewport::new(64.0, 64.0, 1.0).expect("viewport");
    for (icon_name, glyph) in [
        ("chevron-left", zenui_icons_lucide::CHEVRON_LEFT),
        ("arrow-right", zenui_icons_lucide::ARROW_RIGHT),
        ("panel-left", zenui_icons_lucide::PANEL_LEFT),
    ] {
        let mut rt_css_flipped = zenui::Runtime::new();
        rt_css_flipped
            .mount(move || {
                zenui::view! {
                    <view class="relative size-full bg-white text-black">
                        <icon glyph={glyph} class="absolute top-2 left-2 size-6 rtl:-scale-x-100" />
                    </view>
                }
            })
            .expect("mount Tailwind RTL icon");
        let mut rt_auto = zenui::Runtime::new();
        rt_auto
            .mount(move || {
                zenui::view! {
                    <view class="relative size-full bg-white text-black">
                        <icon glyph={glyph} class="absolute top-2 left-2 size-6" />
                    </view>
                }
            })
            .expect("mount auto-mirror RTL icon");
        let mut rt_no_mirror = zenui::Runtime::new();
        rt_no_mirror
            .mount(move || {
                zenui::view! {
                    <view class="relative size-full bg-white text-black">
                        <icon glyph={glyph} mirror={false} class="absolute top-2 left-2 size-6" />
                    </view>
                }
            })
            .expect("mount mirror=false icon");

        let snap_css = rt_css_flipped.presentation().expect("css flipped snapshot");
        let snap_auto = rt_auto.presentation().expect("auto snapshot");
        let snap_no_mirror = rt_no_mirror.presentation().expect("no-mirror snapshot");
        let rtl_env = test_env().with_direction(Direction::Rtl);

        let scene_ltr = Scene::build_with(
            &snap_auto,
            viewport,
            &test_env(),
            &InteractionPaths::default(),
        )
        .expect("LTR scene");
        let scene_rtl_auto =
            Scene::build_with(&snap_auto, viewport, &rtl_env, &InteractionPaths::default())
                .expect("RTL auto-mirror scene");
        let scene_rtl_no_mirror = Scene::build_with(
            &snap_no_mirror,
            viewport,
            &rtl_env,
            &InteractionPaths::default(),
        )
        .expect("RTL mirror=false scene");
        let scene_rtl_css =
            Scene::build_with(&snap_css, viewport, &rtl_env, &InteractionPaths::default())
                .expect("RTL css-flip scene");

        let rect_auto = scene_rtl_auto
            .elements()
            .iter()
            .find(|el| el.visual() == Visual::Icon)
            .expect("icon")
            .rect();
        let rect_no_mirror = scene_rtl_no_mirror
            .elements()
            .iter()
            .find(|el| el.visual() == Visual::Icon)
            .expect("icon")
            .rect();
        assert_eq!(
            rect_auto, rect_no_mirror,
            "{icon_name} must occupy the exact same layout rect in both scenes"
        );

        let px_ltr = render(&context, &scene_ltr, TextureFormat::Bgra8Unorm, 64, 64);
        let px_rtl_auto = render(&context, &scene_rtl_auto, TextureFormat::Bgra8Unorm, 64, 64);
        let px_rtl_no_mirror = render(
            &context,
            &scene_rtl_no_mirror,
            TextureFormat::Bgra8Unorm,
            64,
            64,
        );
        let px_rtl_css = render(&context, &scene_rtl_css, TextureFormat::Bgra8Unorm, 64, 64);
        assert!(
            px_ltr.differing(&px_rtl_no_mirror).is_empty(),
            "with `mirror={{false}}`, `{icon_name}` must render identical pixels in LTR and RTL"
        );
        assert!(
            !px_rtl_auto.differing(&px_rtl_no_mirror).is_empty(),
            "directional `{icon_name}` must auto-mirror in RTL relative to `mirror={{false}}`"
        );
        assert!(
            !px_rtl_css.differing(&px_rtl_no_mirror).is_empty(),
            "explicit `rtl:-scale-x-100` on directional `{icon_name}` must mirror once (no double-flip)"
        );
        // 自动镜像与显式 `rtl:-scale-x-100` 对同一轴对齐图标须产出近似重合的镜像墨迹（绝非偏移/裁切假阳性）。
        let mut max_mirror_diff = 0u8;
        for y in 0..64u32 {
            for x in 0..64u32 {
                let a = px_rtl_auto.at(x, y);
                let b = px_rtl_css.at(x, y);
                for c in 0..4 {
                    max_mirror_diff = max_mirror_diff.max(a[c].abs_diff(b[c]));
                }
            }
        }
        assert!(
            max_mirror_diff <= 16,
            "auto-mirrored `{icon_name}` pixels must align with explicit `rtl:-scale-x-100` mirror (max channel diff={max_mirror_diff})"
        );
    }

    // 非方向性图标（`CHECK`、`SEARCH`）在 RTL 下（含省略 `mirror` 与显式 `mirror={true}`）必须与 LTR 零像素差异。
    for (icon_name, glyph) in [
        ("check", zenui_icons_lucide::CHECK),
        ("search", zenui_icons_lucide::SEARCH),
    ] {
        for explicit_true in [false, true] {
            let mut rt = zenui::Runtime::new();
            rt.mount(move || {
                if explicit_true {
                    zenui::view! {
                        <view class="relative size-full bg-white text-black">
                            <icon glyph={glyph} mirror={true} class="absolute top-2 left-2 size-6" />
                        </view>
                    }
                } else {
                    zenui::view! {
                        <view class="relative size-full bg-white text-black">
                            <icon glyph={glyph} class="absolute top-2 left-2 size-6" />
                        </view>
                    }
                }
            })
            .expect("mount non-directional icon");
            let snap = rt.presentation().expect("snapshot");
            let rtl_env = test_env().with_direction(Direction::Rtl);
            let scene_ltr =
                Scene::build_with(&snap, viewport, &test_env(), &InteractionPaths::default())
                    .expect("LTR scene");
            let scene_rtl =
                Scene::build_with(&snap, viewport, &rtl_env, &InteractionPaths::default())
                    .expect("RTL scene");
            let px_ltr = render(&context, &scene_ltr, TextureFormat::Bgra8Unorm, 64, 64);
            let px_rtl = render(&context, &scene_rtl, TextureFormat::Bgra8Unorm, 64, 64);
            assert!(
                px_ltr.differing(&px_rtl).is_empty(),
                "non-directional `{icon_name}` (explicit_true={explicit_true}) must render identical pixels in LTR and RTL"
            );
        }
    }
}

#[test]
fn lucide_stroked_dot_icons_render_dots_and_respect_fill_none_and_stroke_zero() {
    let Some(context) = context() else {
        return;
    };
    let viewport = Viewport::new(64.0, 64.0, 1.0).expect("viewport");
    let white_bgra = [255, 255, 255, 255];
    for (icon_name, glyph, dot_y_design) in [
        ("info", zenui_icons_lucide::INFO, 8.0_f32),
        (
            "triangle-alert",
            zenui_icons_lucide::TRIANGLE_ALERT,
            17.0_f32,
        ),
    ] {
        let mut rt_fill_none = zenui::Runtime::new();
        rt_fill_none
            .mount(move || {
                zenui::view! {
                    <view class="size-full bg-white p-2 text-black">
                        <icon glyph={glyph} class="size-12 fill-none stroke-current" />
                    </view>
                }
            })
            .expect("mount fill-none icon");
        let snap = rt_fill_none.presentation().expect("snapshot");
        let scene = Scene::build_with(&snap, viewport, &test_env(), &InteractionPaths::default())
            .expect("stroked icon scene");
        let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 64, 64);
        let icon_el = scene
            .elements()
            .iter()
            .find(|el| el.visual() == Visual::Icon)
            .expect("icon element")
            .icon()
            .expect("icon placement");
        let dot_pt = icon_el.point(zenui_render::IconPoint::new(12.0, dot_y_design));
        let cx = dot_pt.x.round() as u32;
        let cy = dot_pt.y.round() as u32;
        let mut dot_drawn = false;
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                let px = pixels.at((cx as i32 + dx) as u32, (cy as i32 + dy) as u32);
                if px != white_bgra {
                    dot_drawn = true;
                }
            }
        }
        assert!(
            dot_drawn,
            "lucide `{icon_name}` stroked dot at design (12, {dot_y_design}) must draw visible pixels even under `fill-none stroke-current`"
        );

        let mut rt_zero = zenui::Runtime::new();
        rt_zero
            .mount(move || {
                zenui::view! {
                    <view class="size-full bg-white p-2 text-black">
                        <icon glyph={glyph} class="size-12 stroke-0" />
                    </view>
                }
            })
            .expect("mount stroke-0 icon");
        let zero_snap = rt_zero.presentation().expect("zero snapshot");
        let zero_scene = Scene::build_with(
            &zero_snap,
            viewport,
            &test_env(),
            &InteractionPaths::default(),
        )
        .expect("stroke-0 icon scene");
        let zero_pixels = render(&context, &zero_scene, TextureFormat::Bgra8Unorm, 64, 64);
        let mut any_non_bg = false;
        for y in 0..64u32 {
            for x in 0..64u32 {
                if zero_pixels.at(x, y) != white_bgra {
                    any_non_bg = true;
                }
            }
        }
        assert!(
            !any_non_bg,
            "Tailwind `stroke-0` on lucide `{icon_name}` must suppress both outlines and stroked dot"
        );
    }
}

#[test]
fn an_outline_paints_width_offset_radius_and_scale_outside_the_border_box() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="p-8">
                <view
                    aria:label="ringed"
                    class="w-10 h-10 rounded-lg outline-2 outline-ring outline-offset-4"
                />
            </view>
        }
    })
    .expect("mount the ring fixture");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("ringed").expect("ringed").id();
    let plain = scene(&snapshot, 100.0, 100.0, 1.0);
    let rect = plain.node(id).expect("ringed element").rect();
    assert_eq!(
        (rect.x, rect.y, rect.width, rect.height),
        (32.0, 32.0, 40.0, 40.0),
        "the outline must not change layout"
    );
    let pixels = render(&context, &plain, TextureFormat::Bgra8Unorm, 100, 100);
    let ring = bgra(TEST_PALETTE.ring);
    let canvas = bgra(TEST_PALETTE.background);
    assert_eq!(
        pixels.at(27, 52),
        ring,
        "the 2pt band sits in the 4pt offset gap"
    );
    assert_eq!(pixels.at(30, 52), canvas, "the gap shows the page");
    assert_eq!(pixels.at(34, 52), canvas, "the border box is not inset");
    assert_eq!(
        pixels.at(27, 27),
        canvas,
        "the outline follows rounded-lg instead of a square corner"
    );

    // 同一份逻辑几何在 2× scale 下按物理像素放大。
    let scaled = scene(&snapshot, 100.0, 100.0, 2.0);
    let pixels = render(&context, &scaled, TextureFormat::Bgra8Unorm, 200, 200);
    assert_eq!(pixels.at(54, 104), ring, "the band doubles with scale");
    assert_eq!(pixels.at(60, 104), canvas, "the gap doubles with scale");
}

#[test]
fn a_focus_visible_ring_paints_only_for_keyboard_modality() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="p-8">
                <button
                    aria:label="ringed"
                    class="w-10 h-10 focus-visible:outline-2 focus-visible:outline-ring focus-visible:outline-offset-4"
                />
            </view>
        }
    })
    .expect("mount the focus fixture");
    app.focus("ringed").expect("focus the button");
    let snapshot = app.presentation().expect("snapshot");
    let id = snapshot.find_label("ringed").expect("ringed").id();
    assert_eq!(snapshot.focus(), Some(id));
    let viewport = Viewport::new(100.0, 100.0, 1.0).expect("viewport");
    let build = |focus_visible: bool| {
        Scene::build_with(
            &snapshot,
            viewport,
            &test_env().with_focus_visible(focus_visible),
            &InteractionPaths::default(),
        )
        .expect("scene")
    };
    let pointer = build(false);
    let keyboard = build(true);
    assert_eq!(
        pointer.node(id).expect("pointer").rect(),
        keyboard.node(id).expect("keyboard").rect(),
        "the focus ring must not move the element"
    );
    let pointer_pixels = render(&context, &pointer, TextureFormat::Bgra8Unorm, 100, 100);
    let keyboard_pixels = render(&context, &keyboard, TextureFormat::Bgra8Unorm, 100, 100);
    assert_eq!(
        pointer_pixels.at(27, 52),
        bgra(TEST_PALETTE.background),
        "pointer focus leaves the ring area untouched"
    );
    assert_eq!(
        keyboard_pixels.at(27, 52),
        bgra(TEST_PALETTE.ring),
        "keyboard focus paints the ring"
    );
}

#[test]
fn the_outline_follows_light_dark_and_high_contrast_themes() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="p-8">
                <view
                    aria:label="ringed"
                    class="w-10 h-10 outline-2 outline-ring outline-offset-4"
                />
            </view>
        }
    })
    .expect("mount the themed fixture");
    let snapshot = app.presentation().expect("snapshot");
    let viewport = Viewport::new(100.0, 100.0, 1.0).expect("viewport");
    let colors = HighContrastColors {
        window: [10, 11, 12, 255],
        window_text: [20, 21, 22, 255],
        button_face: [30, 31, 32, 255],
        button_highlight: [40, 41, 42, 255],
        button_shadow: [50, 51, 52, 255],
        gray_text: [60, 61, 62, 255],
        highlight: [70, 71, 72, 255],
        highlight_text: [80, 81, 82, 255],
        window_frame: [90, 91, 92, 255],
    };
    for theme in [Theme::light(), Theme::dark(), Theme::high_contrast(colors)] {
        let env = SceneEnv::default().with_theme(theme.clone());
        let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
            .expect("themed ring scene");
        let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 100, 100);
        let ring = theme
            .color(ColorToken::Ring)
            .expect("the theme covers the ring token");
        assert_eq!(
            pixels.at(27, 52),
            bgra(ring),
            "the band uses the {} theme's ring token",
            theme.mode()
        );
        let background = theme
            .color(ColorToken::Background)
            .expect("the theme covers the background token");
        assert_eq!(
            pixels.at(30, 52),
            bgra(background),
            "the gap shows the {} theme's background",
            theme.mode()
        );
    }
}

/// 用给定场景环境构建带图像登记表的场景。
fn image_scene(snapshot: &PresentationSnapshot, env: &SceneEnv, width: f32, height: f32) -> Scene {
    let viewport = Viewport::new(width, height, 1.0).expect("viewport");
    Scene::build_with(snapshot, viewport, env, &InteractionPaths::default()).expect("image scene")
}

fn solid_image(
    width: u32,
    height: u32,
    rgba: [u8; 4],
    alpha: zenui_render::ImageAlphaMode,
) -> zenui_render::ImageAsset {
    let pixels = (0..width * height).flat_map(|_| rgba).collect::<Vec<_>>();
    let info = zenui_render::ImageInfo::new(width, height)
        .expect("valid dimensions")
        .with_alpha(alpha);
    zenui_render::ImageAsset::from_pixels(info, pixels).expect("valid pixels")
}

fn image_nodes(scene: &Scene) -> Vec<&zenui_render::SceneElement> {
    scene
        .elements()
        .iter()
        .filter(|element| element.visual() == Visual::Image)
        .collect()
}

#[test]
fn images_render_fit_modes_and_rounded_clipping() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex-col">
                <image name="dot" class="w-20 h-10 object-fill" />
                <image name="dot" class="w-20 h-10 object-contain object-left" />
                <image name="dot" class="w-10 h-10 object-fill rounded-full" />
            </view>
        }
    })
    .expect("mount the image fixture");
    let snapshot = app.presentation().expect("snapshot");
    let dot = solid_image(
        1,
        1,
        [255, 0, 0, 255],
        zenui_render::ImageAlphaMode::Straight,
    );
    let env = test_env().with_images(zenui_render::ImageRegistry::new().with("dot", dot));
    let scene = image_scene(&snapshot, &env, 200.0, 200.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);
    let images = image_nodes(&scene);
    assert_eq!(images.len(), 3, "three image leaves");

    let fill = images[0].rect();
    assert_eq!(
        pixels.at((fill.x + 40.0) as u32, (fill.y + 20.0) as u32),
        RED_BGRA,
        "object-fill stretches the image across the content box"
    );
    assert_eq!(
        pixels.at(fill.x as u32, fill.y as u32),
        RED_BGRA,
        "fill also paints the content-box corner"
    );

    let contain = images[1].rect();
    let left = pixels.at(
        (contain.x + 10.0) as u32,
        (contain.y + contain.height / 2.0) as u32,
    );
    assert_eq!(left, RED_BGRA, "contain draws the 40x40 image at the left");
    assert_eq!(
        pixels.at(
            (contain.x + 70.0) as u32,
            (contain.y + contain.height / 2.0) as u32
        ),
        BLUE_BGRA,
        "contain leaves the uncovered half showing the canvas"
    );

    let round = images[2].rect();
    assert_eq!(
        pixels.at(round.x as u32, round.y as u32),
        BLUE_BGRA,
        "rounded-full clips the image corner"
    );
    assert_eq!(
        pixels.at(
            (round.x + round.width / 2.0) as u32,
            (round.y + round.height / 2.0) as u32
        ),
        RED_BGRA,
        "the rounded image center stays painted"
    );
}

#[test]
fn cover_crops_the_image_to_the_content_box() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <image name="pair" class="w-20 h-10 object-cover" />
            </view>
        }
    })
    .expect("mount the cover fixture");
    let snapshot = app.presentation().expect("snapshot");
    // 2x1 图像：左半红、右半蓝；cover 把它铺成 80x40，左右半保持。
    let pair = zenui_render::ImageAsset::from_pixels(
        zenui_render::ImageInfo::new(2, 1).expect("valid dimensions"),
        vec![255, 0, 0, 255, 0, 0, 255, 255],
    )
    .expect("valid pixels");
    let env = test_env().with_images(zenui_render::ImageRegistry::new().with("pair", pair));
    let scene = image_scene(&snapshot, &env, 200.0, 200.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);
    let rect = image_nodes(&scene)[0].rect();
    assert_eq!(
        pixels.at((rect.x + 10.0) as u32, (rect.y + rect.height / 2.0) as u32),
        RED_BGRA,
        "the left texel stays on the left"
    );
    assert_eq!(
        pixels.at((rect.x + 70.0) as u32, (rect.y + rect.height / 2.0) as u32),
        BLUE_BGRA,
        "the right texel stays on the right"
    );
}

#[test]
fn translucent_images_blend_and_honor_opacity() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex-col bg-surface">
                <image aria:label="full" name="ghost" class="w-20 h-10 object-fill" />
                <image aria:label="faded" name="ghost" class="w-20 h-10 object-fill opacity-50" />
                <image aria:label="clear" name="clear" class="w-20 h-10 object-fill" />
            </view>
        }
    })
    .expect("mount the translucent fixture");
    let snapshot = app.presentation().expect("snapshot");
    let ghost = solid_image(
        1,
        1,
        [255, 0, 0, 128],
        zenui_render::ImageAlphaMode::Straight,
    );
    let clear = solid_image(1, 1, [0, 0, 0, 0], zenui_render::ImageAlphaMode::Straight);
    let env = test_env().with_images(
        zenui_render::ImageRegistry::new()
            .with("ghost", ghost)
            .with("clear", clear),
    );
    let scene = image_scene(&snapshot, &env, 200.0, 200.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);
    let node_by_label = |label: &str| {
        scene
            .node(snapshot.find_label(label).expect(label).id())
            .expect(label)
    };
    let probe = |element: &zenui_render::SceneElement| {
        pixels.at(
            (element.rect().x + 40.0) as u32,
            (element.rect().y + 20.0) as u32,
        )
    };
    // BGRA：红通道在 [2]，绿通道在 [1]。
    // CSS 2.2 Appendix E 下 `opacity-50` 建立层叠上下文（桶 5）晚于非 SC 同级绘制，
    // 因此按标签而非绘制序索引定位三张图像。
    let full = probe(node_by_label("full"));
    let faded = probe(node_by_label("faded"));
    assert!(
        full[2] > 100 && full[1] < 200,
        "a 50% alpha red image blends over the green surface: {full:?}"
    );
    assert!(
        faded[1] > full[1] && faded[2] < full[2],
        "opacity-50 fades the image toward the surface: {full:?} -> {faded:?}"
    );
    assert_eq!(
        probe(node_by_label("clear")),
        GREEN_BGRA,
        "a fully transparent image leaves the surface untouched"
    );
}

#[test]
fn image_textures_follow_the_device_epoch_and_are_shared_per_content() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex-col">
                <image name="dot" class="w-4 h-4 object-fill" />
                <image name="dot" class="w-4 h-4 object-fill" />
            </view>
        }
    })
    .expect("mount the shared image fixture");
    let snapshot = app.presentation().expect("snapshot");
    let dot = solid_image(
        1,
        1,
        [255, 0, 0, 255],
        zenui_render::ImageAlphaMode::Straight,
    );
    let env = test_env().with_images(zenui_render::ImageRegistry::new().with("dot", dot));
    let scene = image_scene(&snapshot, &env, 100.0, 100.0);
    let format = TextureFormat::Bgra8Unorm;
    let config = RenderTargetConfig::new(format, 100, 100).expect("target config");
    let mut first = GpuRenderer::new(&context, config);
    let before = first.image_texture_stats();
    assert_eq!((before.uploads(), before.resident()), (0, 0));
    let pixels = render_into(&context, &mut first, &scene, format, 100, 100);
    assert_eq!(
        image_nodes(&scene)[0].rect().width,
        16.0,
        "the fixture renders image leaves"
    );
    let stats = first.image_texture_stats();
    assert_eq!(stats.uploads(), 1, "two leaves share one content texture");
    assert_eq!(stats.resident(), 1);
    let again = render_into(&context, &mut first, &scene, format, 100, 100);
    assert_eq!(
        first.image_texture_stats().uploads(),
        1,
        "the same epoch reuses the uploaded texture"
    );
    assert_eq!(again.differing(&pixels), Vec::new());

    let mut second = GpuRenderer::new(&context, config);
    let epoch = second.device_epoch();
    assert_ne!(epoch, first.device_epoch(), "a rebuild gets a new epoch");
    let rebuilt = render_into(&context, &mut second, &scene, format, 100, 100);
    assert_eq!(
        second.image_texture_stats().uploads(),
        1,
        "the new epoch uploads its own attachment"
    );
    assert_eq!(second.image_texture_stats().epoch(), epoch);
    assert_eq!(rebuilt.differing(&pixels), Vec::new());
}

#[test]
fn image_sampling_matches_solid_color_painting_for_midtones() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex-col">
                <view
                    class="w-20 h-10"
                    style:background={once(Color::Literal([128, 128, 128, 255]))}
                />
                <image name="gray" class="w-20 h-10 object-fill" />
            </view>
        }
    })
    .expect("mount the midtone fixture");
    let snapshot = app.presentation().expect("snapshot");
    let gray = solid_image(
        1,
        1,
        [128, 128, 128, 255],
        zenui_render::ImageAlphaMode::Straight,
    );
    let env = test_env().with_images(zenui_render::ImageRegistry::new().with("gray", gray));
    let scene = image_scene(&snapshot, &env, 200.0, 200.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);
    let rect = image_nodes(&scene)[0].rect();
    let solid = scene
        .elements()
        .iter()
        .find(|element| element.resolved_style().background().is_some())
        .expect("solid rectangle")
        .rect();
    assert_eq!(
        pixels.at((rect.x + 40.0) as u32, (rect.y + 20.0) as u32),
        pixels.at((solid.x + 40.0) as u32, (solid.y + 20.0) as u32),
        "image texels and solid paint use the same color interpretation"
    );
}

#[test]
fn images_scale_with_the_viewport_dpi() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <image name="dot" class="w-20 h-10 object-fill" />
            </view>
        }
    })
    .expect("mount the dpi image fixture");
    let snapshot = app.presentation().expect("snapshot");
    let dot = solid_image(
        1,
        1,
        [255, 0, 0, 255],
        zenui_render::ImageAlphaMode::Straight,
    );
    let env = test_env().with_images(zenui_render::ImageRegistry::new().with("dot", dot));
    let viewport = Viewport::new(100.0, 100.0, 2.0).expect("viewport");
    let scene = Scene::build_with(&snapshot, viewport, &env, &InteractionPaths::default())
        .expect("image scene");
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);
    let rect = image_nodes(&scene)[0].rect();
    assert_eq!((rect.width, rect.height), (80.0, 40.0));
    assert_eq!(
        pixels.at(80, 40),
        RED_BGRA,
        "the 80x40 logical image covers 160x80 physical pixels"
    );
    assert_eq!(
        pixels.at(170, 10),
        BLUE_BGRA,
        "the canvas outside the image stays background"
    );
}

#[test]
fn a_box_shadow_paints_outside_the_box() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="p-8 bg-surface">
                <view aria:label="card" class="w-10 h-10 shadow-lg bg-primary" />
            </view>
        }
    })
    .expect("mount the shadow fixture");
    let snapshot = app.presentation().expect("snapshot");
    let scene = scene(&snapshot, 160.0, 160.0, 1.0);
    let card = scene
        .node(snapshot.find_label("card").expect("card").id())
        .expect("card geometry");
    let rect = card.rect();
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 160, 160);

    assert_eq!(
        pixels.at(
            (rect.x + rect.width / 2.0) as u32,
            (rect.y + rect.height / 2.0) as u32
        ),
        bgra(TEST_PALETTE.accent),
        "the box itself keeps its background"
    );
    let below = RectLike {
        x: rect.x + 8.0,
        y: rect.bottom() + 1.0,
        width: rect.width - 16.0,
        height: 8.0,
    };
    assert!(
        pixels.any_in(below, |pixel| pixel != GREEN_BGRA),
        "shadow-lg paints below the box"
    );
    assert_eq!(
        pixels.at((rect.x + rect.width / 2.0) as u32, (rect.y - 14.0) as u32),
        GREEN_BGRA,
        "the downward shadow does not paint far above the box"
    );
    assert_ne!(
        scene.hit_test(zenui_render::Point::new(
            rect.x + rect.width / 2.0,
            rect.bottom() + 4.0
        )),
        Some(card.id()),
        "the shadow is not a hit target"
    );
}

#[test]
fn a_paint_transform_moves_pixels_without_moving_geometry() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="p-8 flex flex-row">
                <view aria:label="moved" class="w-10 h-10 bg-primary translate-y-2" />
                <view aria:label="beside" class="w-10 h-10 bg-muted" />
            </view>
        }
    })
    .expect("mount the transform fixture");
    let snapshot = app.presentation().expect("snapshot");
    let scene = scene(&snapshot, 160.0, 160.0, 1.0);
    let moved = scene
        .node(snapshot.find_label("moved").expect("moved").id())
        .expect("moved geometry");
    let rect = moved.rect();
    assert_eq!(
        moved.resolved_style().transform().translate_y(),
        8.0,
        "translate-y-2 is eight logical points"
    );
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 160, 160);
    let x = (rect.x + rect.width / 2.0) as u32;
    assert_eq!(
        pixels.at(x, (rect.y + 2.0) as u32),
        BLUE_BGRA,
        "the stable box top is no longer painted"
    );
    assert_eq!(
        pixels.at(x, (rect.bottom() + 4.0) as u32),
        bgra(TEST_PALETTE.accent),
        "the translated pixels appear below the stable box"
    );
    // ADR-0077：命中测试经元素逆变换对齐变换后像素，而非停留在稳定布局框上。
    assert_ne!(
        scene.hit_test(zenui_render::Point::new(rect.x + 4.0, rect.y + 2.0)),
        Some(moved.id()),
        "the vacated top strip of the layout rect is no longer hit-testable"
    );
    assert_eq!(
        scene.hit_test(zenui_render::Point::new(rect.x + 4.0, rect.bottom() + 4.0)),
        Some(moved.id()),
        "the translated pixels are hit-testable at their visual position"
    );
}

// ── 彩色字形与 Emoji 回退的离屏像素回归 ──────────────────────────────
//
// 夹具是 `zenui-test-support` 里检入的合成字体：COLR 图层的左半红、右半
// 绿，另有一条 50% alpha 的蓝色竖条；CBDT PNG 左红右绿、中心黄色；
// Unsupported 字形声明了原始 BGRA 位图但没有轮廓。测试主题把 surface 改成
// 蓝色，三种颜色互不混淆。

/// 彩色字形用例的测试主题：蓝色 surface。
fn color_theme() -> Theme {
    let mut theme = test_theme();
    theme
        .set(
            TokenId::Color(ColorToken::Surface),
            TokenValue::Color([0, 0, 255, 255]),
        )
        .expect("a color value fits a color token");
    theme
}

fn color_text_snapshot(text: &'static str, size: i32) -> (PresentationSnapshot, NodeId) {
    let id = NodeId::mint(1, NodeRef::new(1, 1).expect("a nonzero generation"));
    let key = NodeId::mint(1, NodeRef::new(2, 1).expect("a nonzero generation")).presentation_key();
    let css = format!("font-size: {size}px; width: 400px");
    let text_node = SnapshotNode::Element(
        SnapshotElement::new(
            id,
            "text",
            Vec::new(),
            None,
            SnapshotSemantics::default(),
            vec![SnapshotNode::Text(SnapshotText::new(key, text.to_owned()))],
        )
        .with_inline_decls(gpu_inline_css(&css)),
    );
    let root = SnapshotNode::Element(SnapshotElement::new(
        NodeId::mint(1, NodeRef::new(9, 1).expect("a nonzero generation")),
        "view",
        Vec::new(),
        None,
        SnapshotSemantics::default(),
        vec![text_node],
    ));
    (
        PresentationSnapshot::new(vec![root], None, Appearance::Light, Vec::new(), 1),
        id,
    )
}

fn color_scene(
    cache: &mut SceneCache,
    snapshot: &PresentationSnapshot,
    width: f32,
    height: f32,
    scale: f32,
) -> Scene {
    Scene::build_cached(
        snapshot,
        Viewport::new(width, height, scale).expect("viewport"),
        &SceneEnv::default().with_theme(color_theme()),
        &InteractionPaths::default(),
        cache,
    )
    .expect("color scene")
}

fn fixture_assets(family: &str, font: &[u8]) -> TextAssets {
    TextAssets::new(family).with_font(FontAsset::new(font))
}

/// 指定格式 run 的首个字形：绝对 x、基线、前进与字号。
fn color_glyph(scene: &Scene, id: NodeId, format: ColorGlyphFormat) -> (f32, f32, f32, f32) {
    let run = scene
        .node(id)
        .expect("text element")
        .text()
        .iter()
        .find(|run| run.color_glyph_format() == format)
        .unwrap_or_else(|| panic!("no {format:?} run"));
    let glyph = run.glyphs().first().expect("a positioned glyph");
    (glyph.x, run.baseline(), glyph.advance, run.font_size())
}

fn scaled(rect: RectLike, scale: f32) -> RectLike {
    RectLike {
        x: rect.x * scale,
        y: rect.y * scale,
        width: rect.width * scale,
        height: rect.height * scale,
    }
}

/// 字形盒内某一相对位置的小探针。
fn glyph_probe(x: f32, baseline: f32, size: f32, fx: f32, fy: f32) -> RectLike {
    RectLike {
        x: x + fx,
        y: baseline - size * fy,
        width: 4.0,
        height: 4.0,
    }
}

fn is_ink(pixel: [u8; 4]) -> bool {
    pixel[0] < 90 && pixel[1] < 90 && pixel[2] < 90
}

#[test]
fn colr_layers_paint_color_and_alpha_at_100_and_150_percent() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let (snapshot, id) = color_text_snapshot("\u{1F600}", 64);
    let mut cache =
        SceneCache::with_text_assets(fixture_assets("ZenUI Color Colr", COLOR_EMOJI_COLR))
            .expect("the COLR fixture registers");
    for scale in [1.0_f32, 1.5] {
        let scene = color_scene(&mut cache, &snapshot, 300.0, 160.0, scale);
        let element = scene.node(id).expect("text element");
        assert_eq!(
            element.text()[0].color_glyph_format(),
            ColorGlyphFormat::Colr
        );
        let (x, baseline, advance, size) = color_glyph(&scene, id, ColorGlyphFormat::Colr);
        let width = (300.0 * scale).round() as u16;
        let height = (160.0 * scale).round() as u16;
        let mut renderer = GpuRenderer::new(
            &context,
            RenderTargetConfig::new(format, width, height).expect("target config"),
        );
        let mut paint = PaintCache::new();
        let (pixels, stats) = render_records(
            &context,
            &mut renderer,
            &scene,
            &mut paint,
            format,
            width,
            height,
        );
        assert_eq!(stats.glyph_fallbacks(), 0, "COLR glyphs are drawable");
        let probe = |fx: f32| {
            scaled(
                glyph_probe(x + advance * fx - 2.0, baseline, size, 0.0, 0.45),
                scale,
            )
        };
        assert!(
            pixels.any_in(probe(0.25), |pixel| pixel == RED_BGRA),
            "the left COLR layer paints red at {scale}x"
        );
        assert!(
            pixels.any_in(probe(0.75), |pixel| pixel == GREEN_BGRA),
            "the right COLR layer paints green at {scale}x"
        );
        let outside = scaled(
            RectLike {
                x: x - 10.0,
                y: baseline - size * 0.45,
                width: 4.0,
                height: 4.0,
            },
            scale,
        );
        assert!(
            !pixels.any_in(outside, |pixel| pixel != BLUE_BGRA),
            "the COLR glyph does not paint left of its advance box at {scale}x"
        );
        // 第三层是 50% alpha 的蓝色竖条，横跨红/绿两半；调色板 alpha 必须
        // 与底层混合，而不是覆盖。
        let strip = |fx: f32| {
            scaled(
                glyph_probe(x + advance * fx - 2.0, baseline, size, 0.0, 0.45),
                scale,
            )
        };
        assert!(
            pixels.any_in(strip(0.45), |pixel| {
                pixel[0] > 80 && pixel[1] < 40 && pixel[2] > 80 && pixel[3] == 255
            }),
            "the translucent layer blends over red at {scale}x"
        );
        assert!(
            pixels.any_in(strip(0.55), |pixel| {
                pixel[0] > 80 && pixel[1] > 80 && pixel[2] < 40 && pixel[3] == 255
            }),
            "the translucent layer blends over green at {scale}x"
        );
    }
}

#[test]
fn cbdt_png_strike_paints_color_pixels() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let (snapshot, id) = color_text_snapshot("\u{1F600}", 32);
    let mut cache =
        SceneCache::with_text_assets(fixture_assets("ZenUI Color Cbdt", COLOR_EMOJI_CBDT))
            .expect("the CBDT fixture registers");
    let scene = color_scene(&mut cache, &snapshot, 300.0, 160.0, 1.0);
    let element = scene.node(id).expect("text element");
    assert_eq!(
        element.text()[0].color_glyph_format(),
        ColorGlyphFormat::Bitmap
    );
    let (x, baseline, advance, size) = color_glyph(&scene, id, ColorGlyphFormat::Bitmap);
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 300, 160).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &scene,
        &mut paint,
        format,
        300,
        160,
    );
    assert_eq!(stats.glyph_fallbacks(), 0);
    let probe = |fx: f32| glyph_probe(x + advance * fx - 2.0, baseline, size, 0.0, 0.5);
    assert!(
        pixels.any_in(probe(0.25), |pixel| pixel == RED_BGRA),
        "the PNG strike's left half is red"
    );
    assert!(
        pixels.any_in(probe(0.75), |pixel| pixel == GREEN_BGRA),
        "the PNG strike's right half is green"
    );
    // 中心是一块黄色不透明方块，与左右两半和页面底色都不同。
    const YELLOW_BGRA: [u8; 4] = [0, 255, 255, 255];
    let center = RectLike {
        x: x + advance * 0.5 - 2.0,
        y: baseline - size * 0.5 - 2.0,
        width: 4.0,
        height: 4.0,
    };
    assert!(
        pixels.any_in(center, |pixel| pixel == YELLOW_BGRA),
        "the PNG strike paints its center pixels"
    );
}

#[test]
fn unsupported_color_glyph_paints_a_marker_and_keeps_other_glyphs() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let (snapshot, id) = color_text_snapshot("A\u{1F600}", 64);
    let mut cache = SceneCache::with_text_assets(fixture_assets(
        "ZenUI Color Unsupported",
        COLOR_EMOJI_UNSUPPORTED,
    ))
    .expect("the unsupported fixture registers");
    let scene = color_scene(&mut cache, &snapshot, 300.0, 160.0, 1.0);
    let element = scene.node(id).expect("text element");
    assert_eq!(
        element.text()[0].color_glyph_format(),
        ColorGlyphFormat::Bitmap,
        "the font still declares a bitmap format"
    );
    let run = &element.text()[0];
    assert_eq!(run.glyphs().len(), 2, "A and the emoji shape in one run");
    let (_, baseline, _, size) = color_glyph(&scene, id, ColorGlyphFormat::Bitmap);
    let a = run.glyphs()[0];
    let emoji = run.glyphs()[1];
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 300, 160).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &scene,
        &mut paint,
        format,
        300,
        160,
    );
    assert_eq!(
        stats.glyph_fallbacks(),
        1,
        "the glyph without an outline is reported explicitly"
    );
    assert!(
        pixels.any_in(
            glyph_probe(a.x + a.advance * 0.3, baseline, size, 0.0, 0.4),
            is_ink
        ),
        "the surrounding glyph still paints its outline"
    );
    assert!(
        pixels.any_in(
            glyph_probe(emoji.x + emoji.advance * 0.5, baseline, size, 0.0, 0.72),
            is_ink
        ),
        "the unsupported glyph leaves a replacement marker at its position"
    );
}

#[test]
fn bitmap_glyphs_above_the_atlas_limit_use_markers_without_panicking() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    // 图集只缓存 128 ppem 以内的字形；更大的 PNG 位图如果进入 glifo 的
    // 直接绘制路径会触碰 Vello GPU 不支持的 Pixmap 图像源。
    let (snapshot, id) = color_text_snapshot("\u{1F600}", 200);
    let mut cache =
        SceneCache::with_text_assets(fixture_assets("ZenUI Color Cbdt", COLOR_EMOJI_CBDT))
            .expect("the CBDT fixture registers");
    let scene = color_scene(&mut cache, &snapshot, 320.0, 240.0, 1.0);
    let (_, baseline, _, size) = color_glyph(&scene, id, ColorGlyphFormat::Bitmap);
    let emoji = scene.node(id).expect("text element").text()[0].glyphs()[0];
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 320, 240).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &scene,
        &mut paint,
        format,
        320,
        240,
    );
    assert_eq!(
        stats.glyph_fallbacks(),
        1,
        "the oversized bitmap glyph is replaced explicitly"
    );
    assert!(
        pixels.any_in(
            glyph_probe(emoji.x + emoji.advance * 0.5, baseline, size, 0.0, 0.72),
            is_ink
        ),
        "the replacement marker paints at the glyph position"
    );
}

#[test]
fn bitmap_atlas_limit_follows_the_absorbed_scale() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    // glifo 把 DPI 缩放吸收进字号；图集上限必须按 100×1.5=150 ppem 判断，
    // 而不是只看逻辑字号 100。
    let (snapshot, id) = color_text_snapshot("\u{1F600}", 100);
    let mut cache =
        SceneCache::with_text_assets(fixture_assets("ZenUI Color Cbdt", COLOR_EMOJI_CBDT))
            .expect("the CBDT fixture registers");

    let plain = color_scene(&mut cache, &snapshot, 320.0, 240.0, 1.0);
    let (x, baseline, advance, size) = color_glyph(&plain, id, ColorGlyphFormat::Bitmap);
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 320, 240).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &plain,
        &mut paint,
        format,
        320,
        240,
    );
    assert_eq!(stats.glyph_fallbacks(), 0, "100 ppem fits the atlas");
    assert!(
        pixels.any_in(
            glyph_probe(x + advance * 0.25 - 2.0, baseline, size, 0.0, 0.5),
            |pixel| pixel == RED_BGRA
        ),
        "the bitmap paints at 100 ppem"
    );

    let scaled_scene = color_scene(&mut cache, &snapshot, 320.0, 240.0, 1.5);
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 480, 360).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &scaled_scene,
        &mut paint,
        format,
        480,
        360,
    );
    assert_eq!(
        stats.glyph_fallbacks(),
        1,
        "the absorbed 150 ppem exceeds the atlas and uses a marker"
    );
    let (x, baseline, _, size) = color_glyph(&scaled_scene, id, ColorGlyphFormat::Bitmap);
    assert!(
        pixels.any_in(
            scaled(
                glyph_probe(x + advance * 0.5, baseline, size, 0.0, 0.72),
                1.5
            ),
            is_ink
        ),
        "the marker is visible at the scaled glyph position"
    );
}

#[test]
fn unsupported_bitmap_data_falls_back_to_the_monochrome_outline() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    // U+1F602 映射到 `fallback`：同样带不支持的原始 BGRA 位图，但有轮廓。
    let (snapshot, id) = color_text_snapshot("\u{1F602}", 64);
    let mut cache = SceneCache::with_text_assets(fixture_assets(
        "ZenUI Color Unsupported",
        COLOR_EMOJI_UNSUPPORTED,
    ))
    .expect("the unsupported fixture registers");
    let scene = color_scene(&mut cache, &snapshot, 300.0, 160.0, 1.0);
    let (x, baseline, advance, size) = color_glyph(&scene, id, ColorGlyphFormat::Bitmap);
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 300, 160).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &scene,
        &mut paint,
        format,
        300,
        160,
    );
    assert_eq!(stats.glyph_fallbacks(), 0, "the outline is drawable");
    for fx in [0.25_f32, 0.75] {
        assert!(
            pixels.any_in(
                glyph_probe(x + advance * fx - 2.0, baseline, size, 0.0, 0.4),
                is_ink
            ),
            "the monochrome outline paints at {fx}"
        );
    }
    assert!(
        !pixels.any_in(
            glyph_probe(x + advance * 0.5, baseline, size, 0.0, 0.4),
            |pixel| pixel == RED_BGRA || pixel == GREEN_BGRA
        ),
        "the unsupported raw bitmap data is never decoded as color"
    );
}

#[test]
fn mixed_monochrome_and_color_runs_paint_both_fonts() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let (snapshot, id) = color_text_snapshot("A\u{1F600}", 64);
    let mut cache = SceneCache::with_text_assets(
        fixture_assets("Tuffy", TUFFY)
            .with_font(FontAsset::new(COLOR_EMOJI_COLR))
            .with_fallback_family("ZenUI Color Colr"),
    )
    .expect("both families register");
    let scene = color_scene(&mut cache, &snapshot, 300.0, 160.0, 1.0);
    let element = scene.node(id).expect("text element");
    assert!(element.text().iter().any(|run| {
        run.color_glyph_format() == ColorGlyphFormat::Monochrome
            && run.font().data.as_ref() == TUFFY
    }));
    let (x, baseline, advance, size) = color_glyph(&scene, id, ColorGlyphFormat::Colr);
    let mono = element
        .text()
        .iter()
        .find(|run| run.color_glyph_format() == ColorGlyphFormat::Monochrome)
        .expect("the Latin run");
    let latin = mono.glyphs().first().expect("the A glyph");
    let mut renderer = GpuRenderer::new(
        &context,
        RenderTargetConfig::new(format, 300, 160).expect("target config"),
    );
    let mut paint = PaintCache::new();
    let (pixels, stats) = render_records(
        &context,
        &mut renderer,
        &scene,
        &mut paint,
        format,
        300,
        160,
    );
    assert_eq!(stats.glyph_fallbacks(), 0);
    assert!(
        pixels.any_in(
            glyph_probe(latin.x + latin.advance * 0.3, baseline, size, 0.0, 0.4),
            is_ink
        ),
        "the monochrome run paints in the text color"
    );
    assert!(
        pixels.any_in(
            glyph_probe(x + advance * 0.25 - 2.0, baseline, size, 0.0, 0.45),
            |pixel| pixel == RED_BGRA
        ),
        "the color run paints its left layer"
    );
    assert!(
        pixels.any_in(
            glyph_probe(x + advance * 0.75 - 2.0, baseline, size, 0.0, 0.45),
            |pixel| pixel == GREEN_BGRA
        ),
        "the color run paints its right layer"
    );
}

#[test]
fn color_glyph_pixels_survive_renderer_rebuild_and_repeat() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let (snapshot, _) = color_text_snapshot("\u{1F600}", 64);
    let mut cache =
        SceneCache::with_text_assets(fixture_assets("ZenUI Color Colr", COLOR_EMOJI_COLR))
            .expect("the COLR fixture registers");
    let scene = color_scene(&mut cache, &snapshot, 300.0, 160.0, 1.0);
    let config = RenderTargetConfig::new(format, 300, 160).expect("target config");
    let mut first = GpuRenderer::new(&context, config);
    let mut paint = PaintCache::new();
    let (baseline, stats) =
        render_records(&context, &mut first, &scene, &mut paint, format, 300, 160);
    assert_eq!(stats.glyph_fallbacks(), 0);
    paint.commit();
    let (again, _) = render_records(&context, &mut first, &scene, &mut paint, format, 300, 160);
    assert_eq!(
        again.differing(&baseline),
        Vec::new(),
        "the same device epoch reuses glyph resources without changing pixels"
    );

    let mut rebuilt = GpuRenderer::new(&context, config);
    assert_ne!(
        rebuilt.device_epoch(),
        first.device_epoch(),
        "a rebuilt renderer gets a new device epoch"
    );
    let mut fresh = PaintCache::new();
    let (pixels, stats) =
        render_records(&context, &mut rebuilt, &scene, &mut fresh, format, 300, 160);
    assert_eq!(stats.glyph_fallbacks(), 0);
    assert_eq!(
        pixels.differing(&baseline),
        Vec::new(),
        "color glyphs render identically after a device rebuild"
    );
}

#[test]
fn a_window_frame_overlay_leaves_the_page_visible() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view>
                <view
                    aria:label="page-box"
                    class="absolute left-0 top-0 bg-primary"
                    style:width={once(px(40.0))}
                    style:height={once(px(40.0))}
                />
                <overlay open={true} frame="window">
                    <view
                        aria:label="panel"
                        class="absolute left-0 bottom-0 bg-muted"
                        style:width={once(px(20.0))}
                        style:height={once(px(20.0))}
                    />
                </overlay>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let scene = scene(&snapshot, 200.0, 200.0, 1.0);
    let pixels = render(&context, &scene, TextureFormat::Bgra8Unorm, 200, 200);

    assert_eq!(
        pixels.at(10, 10),
        bgra(scene.palette().accent),
        "a window-frame overlay is a positioning layer and must not paint the surface over the page"
    );
    let panel = scene
        .node(snapshot.find_label("panel").expect("panel").id())
        .expect("scene panel")
        .rect();
    assert_eq!(
        pixels.at((panel.x + 4.0) as u32, (panel.y + 4.0) as u32),
        bgra(scene.palette().control),
        "the overlay's own panel still paints"
    );
}

#[test]
fn incremental_ancestor_hover_text_color_matches_fresh_scene_pixel_exact() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                aria:label="hover-parent"
                class="w-[240px] h-[80px] bg-[#101010] text-[#ff0000] hover:text-[#00ff00]"
            >
                <text aria:label="inherited-child">"Inherited hover text"</text>
                <view class="text-[#0000ff]">
                    <text aria:label="overridden-child">"Overridden text"</text>
                </view>
            </view>
        }
    })
    .expect("mount");
    let snapshot = app.presentation().expect("snapshot");
    let parent_id = snapshot.find_label("hover-parent").expect("parent").id();
    let viewport = Viewport::new(260.0, 100.0, 1.0).expect("viewport");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets.clone()).expect("cache");
    let base_env = test_env();

    let initial = Scene::build_cached(
        &snapshot,
        viewport,
        &base_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("initial scene");
    assert_eq!(initial.layout_stats().full_rebuilds(), 1);

    let hover_env = base_env.clone().with_hovered(Some(parent_id));
    let hover_paths = InteractionPaths::new(vec![parent_id], Vec::new(), Vec::new(), 1);
    let incremental =
        Scene::build_cached(&snapshot, viewport, &hover_env, &hover_paths, &mut cache)
            .expect("incremental hover scene");
    assert_eq!(incremental.layout_stats().full_rebuilds(), 0);
    assert_eq!(
        incremental.layout_stats().styles_resolved(),
        3,
        "hover on parent resolves parent, inherited child, and override wrapper, pruning override's text child"
    );

    let mut fresh_cache = SceneCache::with_text_assets(assets).expect("fresh cache");
    let fresh = Scene::build_cached(
        &snapshot,
        viewport,
        &hover_env,
        &hover_paths,
        &mut fresh_cache,
    )
    .expect("fresh hover scene");

    let format = TextureFormat::Bgra8Unorm;
    let inc_pixels = render(&context, &incremental, format, 260, 100);
    let fresh_pixels = render(&context, &fresh, format, 260, 100);
    assert_eq!(
        inc_pixels.differing(&fresh_pixels),
        Vec::new(),
        "incremental ancestor hover:text-* scene must render pixel-for-pixel identical to fresh build"
    );
}

#[test]
fn s03_multi_layer_and_inset_box_shadows_render_exact_pixels() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 240px; height: 140px; background-color: #ffffff; padding: 20px" class="flex flex-row gap-[40px]">
                <view
                    aria:label="OuterMulti"
                    style="width: 40px; height: 40px; background-color: transparent; box-shadow: 10px 0px 0px 0px #ff0000, 22px 0px 0px 0px #0000ff"
                />
                <view
                    aria:label="InsetBox"
                    style="width: 60px; height: 60px; background-color: #ffffff; border: 4px solid #000000; box-shadow: inset 14px 0px 0px 0px #00ff00"
                />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let sc = scene(&snap, 240.0, 140.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 240, 140);

    let white = bgra([255, 255, 255, 255]);
    let red = bgra([255, 0, 0, 255]);
    let blue = bgra([0, 0, 255, 255]);
    let green = bgra([0, 255, 0, 255]);

    // 1. Transparent background box with 2 outer shadow layers: interior stays white (EvenOdd cutout!),
    //    first shadow (red) paints on top of second shadow (blue) where they overlap.
    let outer = sc
        .node(snap.find_label("OuterMulti").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((outer.x + 20.0) as u32, (outer.y + 20.0) as u32),
        white,
        "outer shadow must be cut out from transparent border-box"
    );
    assert_eq!(
        px.at((outer.right() + 5.0) as u32, (outer.y + 20.0) as u32),
        red,
        "first shadow layer (red) paints above second layer"
    );
    assert_eq!(
        px.at((outer.right() + 16.0) as u32, (outer.y + 20.0) as u32),
        blue,
        "second shadow layer (blue) extends beyond first layer"
    );

    // 2. Inset shadow paints inside padding-box and never leaks outside border-box.
    let inset = sc
        .node(snap.find_label("InsetBox").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((inset.x + 10.0) as u32, (inset.y + 30.0) as u32),
        green,
        "inset shadow must fill left padding-box band"
    );
    assert_eq!(
        px.at((inset.x + 36.0) as u32, (inset.y + 30.0) as u32),
        white,
        "inset shadow must stop before center"
    );
    assert_eq!(
        px.at((inset.x - 3.0) as u32, (inset.y + 30.0) as u32),
        white,
        "inset shadow must not leak outside border-box"
    );
}

#[test]
fn s03_gradients_linear_radial_conic_repeating_and_bg_clip_text() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 320px; height: 200px; background-color: #ffffff; padding: 10px" class="flex flex-col gap-[10px]">
                <view class="flex flex-row gap-[10px]">
                    <view
                        aria:label="Linear"
                        style="width: 60px; height: 40px; background-image: linear-gradient(90deg, #ff0000, #0000ff)"
                    />
                    <view
                        aria:label="Radial"
                        style="width: 60px; height: 60px; background-image: radial-gradient(circle at center, #00ff00, #0000ff)"
                    />
                    <view
                        aria:label="Conic"
                        style="width: 60px; height: 60px; background-image: conic-gradient(from 0deg, #ff0000 0deg 90deg, #00ff00 90deg 180deg, #0000ff 180deg 270deg, #ffff00 270deg 360deg)"
                    />
                    <view
                        aria:label="Repeat"
                        style="width: 60px; height: 40px; background-image: repeating-linear-gradient(90deg, #ff0000 0px 10px, #0000ff 10px 20px)"
                    />
                </view>
                <text
                    aria:label="ClipText"
                    style="font-size: 32px; font-weight: 700; width: 220px; height: 48px; color: transparent; background-image: linear-gradient(90deg, #ff0000, #0000ff); background-clip: text"
                >"WWWWWW"</text>
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let viewport = Viewport::new(320.0, 200.0, 1.0).expect("viewport");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        viewport,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 320, 200);

    // 1. Linear gradient: left=red, mid=purple, right=blue (BGRA).
    let lin = sc
        .node(snap.find_label("Linear").unwrap().id())
        .unwrap()
        .rect();
    let p_l = px.at((lin.x + 2.0) as u32, (lin.y + 20.0) as u32);
    let p_m = px.at((lin.x + 30.0) as u32, (lin.y + 20.0) as u32);
    let p_r = px.at((lin.right() - 2.0) as u32, (lin.y + 20.0) as u32);
    assert!(
        p_l[2] > 220 && p_l[0] < 35,
        "linear left must be red: {p_l:?}"
    );
    assert!(
        p_m[2] > 90 && p_m[0] > 90,
        "linear mid must blend red+blue: {p_m:?}"
    );
    assert!(
        p_r[0] > 220 && p_r[2] < 35,
        "linear right must be blue: {p_r:?}"
    );

    // 2. Radial gradient: center=green, corner=blue.
    let rad = sc
        .node(snap.find_label("Radial").unwrap().id())
        .unwrap()
        .rect();
    let p_c = px.at((rad.x + 30.0) as u32, (rad.y + 30.0) as u32);
    let p_edge = px.at((rad.x + 2.0) as u32, (rad.y + 2.0) as u32);
    assert!(
        p_c[1] > 220 && p_c[0] < 35,
        "radial center must be green: {p_c:?}"
    );
    assert!(
        p_edge[0] > 220 && p_edge[1] < 35,
        "radial corner must be blue: {p_edge:?}"
    );

    // 3. Conic gradient: 4 quadrants (top-right=red, bottom-right=green, bottom-left=blue, top-left=yellow).
    let con = sc
        .node(snap.find_label("Conic").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((con.x + 45.0) as u32, (con.y + 15.0) as u32),
        bgra([255, 0, 0, 255])
    );
    assert_eq!(
        px.at((con.x + 45.0) as u32, (con.y + 45.0) as u32),
        bgra([0, 255, 0, 255])
    );
    assert_eq!(
        px.at((con.x + 15.0) as u32, (con.y + 45.0) as u32),
        bgra([0, 0, 255, 255])
    );
    assert_eq!(
        px.at((con.x + 15.0) as u32, (con.y + 15.0) as u32),
        bgra([255, 255, 0, 255])
    );

    // 4. Repeating linear gradient stripes: red [0,10), blue [10,20), red [20,30), blue [30,40).
    let rep = sc
        .node(snap.find_label("Repeat").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((rep.x + 5.0) as u32, (rep.y + 20.0) as u32),
        bgra([255, 0, 0, 255])
    );
    assert_eq!(
        px.at((rep.x + 15.0) as u32, (rep.y + 20.0) as u32),
        bgra([0, 0, 255, 255])
    );
    assert_eq!(
        px.at((rep.x + 25.0) as u32, (rep.y + 20.0) as u32),
        bgra([255, 0, 0, 255])
    );
    assert_eq!(
        px.at((rep.x + 35.0) as u32, (rep.y + 20.0) as u32),
        bgra([0, 0, 255, 255])
    );

    // 5. `background-clip: text` fills only glyph pixels (background stays white) with red->blue gradient.
    let ct = sc
        .node(snap.find_label("ClipText").unwrap().id())
        .unwrap()
        .rect();
    let white = bgra([255, 255, 255, 255]);
    assert_eq!(
        px.at((ct.right() - 2.0) as u32, (ct.bottom() - 2.0) as u32),
        white,
        "background-clip: text must not fill box background behind glyphs"
    );
    let mut left_red_glyph = false;
    let mut right_blue_glyph = false;
    for y in (ct.y as u32)..(ct.bottom() as u32) {
        for x in (ct.x as u32)..((ct.x + 60.0) as u32) {
            let p = px.at(x, y);
            if p != white && p[2] > 180 && p[0] < 100 {
                left_red_glyph = true;
            }
        }
        for x in ((ct.x + 120.0) as u32)..((ct.right()) as u32) {
            let p = px.at(x, y);
            if p != white && p[0] > 140 && p[2] < 140 {
                right_blue_glyph = true;
            }
        }
    }
    assert!(
        left_red_glyph,
        "left glyphs must be painted red by text-clipped gradient"
    );
    assert!(
        right_blue_glyph,
        "right glyphs must be painted blue by text-clipped gradient"
    );
}

#[test]
fn s03_per_corner_elliptical_radius_per_side_inset_borders_and_outline_styles() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 320px; height: 140px; background-color: #ffffff; padding: 16px" class="flex flex-row gap-[20px]">
                <view
                    aria:label="Elliptical"
                    style="width: 60px; height: 60px; background-color: #ff0000; border-radius: 32px 0px 0px 0px / 14px 0px 0px 0px"
                />
                <view
                    aria:label="PerSide"
                    style="width: 60px; height: 60px; background-color: #ffffff; border-top: 8px solid #ff0000; border-right: 8px solid #00ff00; border-bottom: 8px solid #0000ff; border-left: 8px solid #ffff00"
                />
                <view
                    aria:label="DashedDouble"
                    style="width: 64px; height: 60px; background-color: #ffffff; border-top: 4px dashed #ff0000; border-bottom: 9px double #0000ff; outline-width: 4px; outline-style: dashed; outline-color: #00ff00; outline-offset: 4px"
                />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let sc = scene(&snap, 320.0, 140.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 320, 140);

    let white = bgra([255, 255, 255, 255]);
    let red = bgra([255, 0, 0, 255]);
    let green = bgra([0, 255, 0, 255]);
    let blue = bgra([0, 0, 255, 255]);
    let yellow = bgra([255, 255, 0, 255]);

    // 1. Elliptical asymmetric corner radius: rx=32, ry=14 on top-left; sharp 0 on top-right.
    //    At (x+15, y+0): pixel [15..16, 0..1] has closest corner (16, 1) => (16/32)^2 + (13/14)^2 = 1.112 > 1
    //    (100% strictly outside the 32/14 ellipse, yet strictly past x=14 so a circular 14px radius would be solid red).
    //    At (x+15, y+1): pixel [15..16, 1..2] has bottom-right corner (16, 2) => (16/32)^2 + (12/14)^2 = 0.985 < 1
    //    (exact analytic coverage ~3.0%, so B/G >= 245 vs 0 for a circular 14px radius).
    let el = sc
        .node(snap.find_label("Elliptical").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(px.at((el.x + 2.0) as u32, (el.y + 2.0) as u32), white);
    assert_eq!(
        px.at((el.x + 15.0) as u32, el.y as u32),
        white,
        "horizontal ellipse radius 32 cuts cleanly outside at (x+15, y)"
    );
    let edge_px = px.at((el.x + 15.0) as u32, (el.y + 1.0) as u32);
    assert!(
        edge_px[0] >= 245 && edge_px[1] >= 245 && edge_px[2] == 255,
        "horizontal ellipse radius 32 leaves ~3% analytic AA tip at (x+15, y+1), got {edge_px:?}"
    );
    assert_eq!(
        px.at((el.x + 2.0) as u32, (el.y + 18.0) as u32),
        red,
        "vertical ellipse radius 14 is solid by y+18"
    );
    assert_eq!(
        px.at((el.right() - 2.0) as u32, (el.y + 2.0) as u32),
        red,
        "top-right 0px corner stays sharp"
    );

    // 2. Per-side CSS standard inset borders: 4 distinct colors + ZERO outside bleed.
    let ps = sc
        .node(snap.find_label("PerSide").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(px.at((ps.x + 30.0) as u32, (ps.y + 4.0) as u32), red);
    assert_eq!(
        px.at((ps.right() - 4.0) as u32, (ps.y + 30.0) as u32),
        green
    );
    assert_eq!(
        px.at((ps.x + 30.0) as u32, (ps.bottom() - 4.0) as u32),
        blue
    );
    assert_eq!(px.at((ps.x + 4.0) as u32, (ps.y + 30.0) as u32), yellow);
    assert_eq!(px.at((ps.x + 30.0) as u32, (ps.y + 30.0) as u32), white);
    // Strict inset check: 1px outside border-box must be clean white.
    assert_eq!(px.at((ps.x + 30.0) as u32, (ps.y - 1.0) as u32), white);
    assert_eq!(px.at((ps.x - 1.0) as u32, (ps.y + 30.0) as u32), white);

    // 3. Dashed border, double border, and dashed outline with offset.
    let dd = sc
        .node(snap.find_label("DashedDouble").unwrap().id())
        .unwrap()
        .rect();
    let mut top_red = 0usize;
    let mut top_white = 0usize;
    for x in (dd.x as u32 + 2)..(dd.right() as u32 - 2) {
        let p = px.at(x, (dd.y + 2.0) as u32);
        if p == red {
            top_red += 1;
        } else if p == white {
            top_white += 1;
        }
    }
    assert!(
        top_red > 5 && top_white > 5,
        "dashed top border must alternate red ({top_red}) and white ({top_white})"
    );
    // Double bottom border (9px): outer blue band, white middle gap, inner blue band.
    assert_eq!(
        px.at((dd.x + 32.0) as u32, (dd.bottom() - 2.0) as u32),
        blue
    );
    assert_eq!(
        px.at((dd.x + 32.0) as u32, (dd.bottom() - 5.0) as u32),
        white
    );
    assert_eq!(
        px.at((dd.x + 32.0) as u32, (dd.bottom() - 8.0) as u32),
        blue
    );
    // Dashed outline outside 4px offset gap: gap stays white, outline band alternates green & white.
    assert_eq!(px.at((dd.x + 32.0) as u32, (dd.y - 2.0) as u32), white);
    let mut out_green = 0usize;
    let mut out_white = 0usize;
    for x in (dd.x as u32)..(dd.right() as u32) {
        let p = px.at(x, (dd.y - 6.0) as u32);
        if p == green {
            out_green += 1;
        } else if p == white {
            out_white += 1;
        }
    }
    assert!(
        out_green > 5 && out_white > 5,
        "dashed outline must alternate green ({out_green}) and white ({out_white})"
    );
}

#[test]
fn s03_2d_transform_skew_matrix_origin_and_transform_box_pixels() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 300px; height: 160px; background-color: #ffffff; position: relative">
                <view
                    aria:label="Skewed"
                    style="position: absolute; left: 20px; top: 20px; width: 40px; height: 40px; background-color: #ff0000; transform: skewX(45deg); transform-origin: 0px 0px"
                />
                <view
                    aria:label="MatrixBox"
                    style="position: absolute; left: 100px; top: 20px; width: 20px; height: 20px; background-color: #00ff00; transform: matrix(1, 0, 0, 1, 30, 10)"
                />
                <view
                    aria:label="ContentBoxScale"
                    style="position: absolute; left: 180px; top: 40px; width: 40px; height: 40px; padding: 10px; background-color: #0000ff; transform: scale(2); transform-origin: 0% 0%; transform-box: content-box"
                />
            </view>
        }
    })
    .expect("mount");
    let snap = app.presentation().expect("snap");
    let sc = scene(&snap, 300.0, 160.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 300, 160);

    let white = bgra([255, 255, 255, 255]);
    let red = bgra([255, 0, 0, 255]);
    let green = bgra([0, 255, 0, 255]);
    let blue = bgra([0, 0, 255, 255]);

    // 1. `skewX(45deg)` from top-left (20,20): bottom row y=55 shifts right by 35px -> [55, 95].
    assert_eq!(
        px.at(25, 55),
        white,
        "bottom-left original area is sheared away"
    );
    assert_eq!(
        px.at(75, 55),
        red,
        "sheared parallelogram covers x=75 at y=55"
    );

    // 2. `matrix(1, 0, 0, 1, 30, 10)` translates (100,20,20,20) to (130,30,20,20).
    assert_eq!(px.at(105, 25), white);
    assert_eq!(px.at(140, 40), green);

    // 3. `transform-box: content-box; transform-origin: 0% 0%; scale(2)` on rect (180,40,40,40) with padding 10:
    //    origin = (190, 50) -> scaled border-box spans [170, 250] x [30, 110]!
    //    (Under border-box origin (180,40) it would span [180,260] x [40,120] leaving (175,35) white!)
    assert_eq!(
        px.at(175, 35),
        blue,
        "content-box origin shifts scaled box top-left to (170, 30)"
    );
    assert_eq!(
        px.at(255, 115),
        white,
        "scaled box ends at (250, 110), not (260, 120)"
    );
}

#[test]
fn s03_text_shadow_overline_caret_accent_and_icon_fill_stroke_pixels() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="width: 280px; height: 140px; background-color: #ffffff; padding: 12px" class="flex flex-col gap-[12px]">
                <text
                    aria:label="FxText"
                    style="font-size: 20px; color: #000000; text-decoration-line: overline; text-decoration-color: #ff0000; text-decoration-thickness: 3px; text-shadow: 0px 18px 0px #0000ff"
                >"MMMM"</text>
                <view class="flex flex-row gap-[16px] items-center">
                    <checkbox aria:label="AccentCb" checked={true} style="accent-color: #00ff00" />
                    <text-input
                        aria:label="CaretInput"
                        value=""
                        style="width: 80px; height: 28px; background-color: #ffffff; caret-color: #ff0000"
                    />
                    <icon aria:label="ColoredIcon" glyph={zenui_icons_lucide::CHECK} style="width: 24px; height: 24px; stroke: #0000ff" />
                </view>
            </view>
        }
    })
    .expect("mount");
    app.focus("CaretInput").expect("focus");
    let snap = app.presentation().expect("snap");
    let viewport = Viewport::new(280.0, 140.0, 1.0).expect("viewport");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        viewport,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 280, 140);

    // 1. Overline decoration is red, text-shadow below is blue.
    let txt = sc
        .node(snap.find_label("FxText").unwrap().id())
        .unwrap()
        .rect();
    let mut found_red_overline = false;
    let mut found_blue_shadow = false;
    for y in (txt.y as u32)..((txt.bottom() + 24.0) as u32) {
        for x in (txt.x as u32)..((txt.x + 80.0) as u32) {
            let p = px.at(x, y);
            if p == bgra([255, 0, 0, 255]) && y < (txt.y as u32 + 12) {
                found_red_overline = true;
            }
            if p == bgra([0, 0, 255, 255]) && y > (txt.y as u32 + 18) {
                found_blue_shadow = true;
            }
        }
    }
    assert!(found_red_overline, "red overline must render above text");
    assert!(
        found_blue_shadow,
        "blue text-shadow must render offset below text"
    );

    // 2. Checked checkbox inner square renders green `accent-color`.
    let cb = sc
        .node(snap.find_label("AccentCb").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((cb.x + 8.0) as u32, (cb.y + 8.0) as u32),
        bgra([0, 255, 0, 255])
    );

    // 3. Focused text-input caret renders red `caret-color`.
    let caret = sc
        .caret(snap.find_label("CaretInput").unwrap().id())
        .expect("caret");
    assert_eq!(
        px.at(
            caret.x.round() as u32,
            (caret.y + caret.height * 0.5) as u32
        ),
        bgra([255, 0, 0, 255])
    );

    // 4. Icon `stroke` paints blue pixels.
    let ic = sc
        .node(snap.find_label("ColoredIcon").unwrap().id())
        .unwrap()
        .rect();
    let mut found_icon_blue = false;
    for y in (ic.y as u32)..(ic.bottom() as u32) {
        for x in (ic.x as u32)..(ic.right() as u32) {
            if px.at(x, y)[0] > 200 && px.at(x, y)[2] < 40 {
                found_icon_blue = true;
            }
        }
    }
    assert!(found_icon_blue, "icon stroke must use explicit blue color");
}

#[test]
fn s03_pseudo_before_after_placeholder_and_selection_render_exact_pixels() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view
                style="width: 280px; height: 180px; background-color: #ffffff; padding: 10px"
                class="flex flex-col gap-[12px] selection:bg-[#00ff00] selection:text-[#ff0000]"
            >
                <view
                    aria:label="PseudoHost"
                    class="flex flex-row gap-[8px] before:content-[''] before:w-[24px] before:h-[24px] before:bg-[#ff0000] hover:before:bg-[#00ff00] after:content-['X'] after:px-[6px] after:h-[24px] after:bg-[#0000ff] after:text-[#ffffff]"
                    style="width: 200px; height: 28px; background-color: #ffffff"
                >
                    <view style="width: 20px; height: 24px; background-color: #cccccc" />
                </view>
                <text-input
                    aria:label="PhInput"
                    placeholder="HHHH"
                    class="placeholder:text-[#ff0000]"
                    style="width: 140px; height: 32px; background-color: #ffffff; color: #000000; border: 1px solid #888888"
                />
                <text-input
                    aria:label="SelInput"
                    value="HHHH"
                    style="width: 140px; height: 32px; background-color: #ffffff; color: #000000; border: 1px solid #888888"
                />
            </view>
        }
    })
    .expect("mount");
    // Select all 4 chars in `SelInput` so ancestor `selection:bg-[#00ff00] selection:text-[#ff0000]` paints!
    app.focus("SelInput").expect("focus SelInput");
    let sel_id = app
        .presentation()
        .expect("pre-snap")
        .find_label("SelInput")
        .unwrap()
        .id();
    app.select_all_node(sel_id).expect("select all");

    let snap = app.presentation().expect("snap");
    let host_id = snap.find_label("PseudoHost").unwrap().id();
    let ph_id = snap.find_label("PhInput").unwrap().id();

    let viewport = Viewport::new(280.0, 180.0, 1.0).expect("viewport");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets.clone()).expect("cache");
    let format = TextureFormat::Bgra8Unorm;
    let config = RenderTargetConfig::new(format, 280, 180).expect("config");
    let mut renderer = GpuRenderer::new(&context, config);
    let mut paint_cache = PaintCache::new();

    let s0 = Scene::build_cached(
        &snap,
        viewport,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("s0");
    let (px0, _) = render_records(
        &context,
        &mut renderer,
        &s0,
        &mut paint_cache,
        format,
        280,
        180,
    );
    paint_cache.commit();

    // 1. `::before` paints red box and `::after` paints blue box with white glyph.
    let before = s0
        .pseudo_element(host_id, PseudoSlot::Before)
        .expect("::before");
    let after = s0
        .pseudo_element(host_id, PseudoSlot::After)
        .expect("::after");
    assert_eq!(
        px0.at(
            (before.rect().x + 12.0) as u32,
            (before.rect().y + 12.0) as u32
        ),
        bgra([255, 0, 0, 255])
    );
    assert_eq!(
        px0.at((after.rect().x + 2.0) as u32, (after.rect().y + 2.0) as u32),
        bgra([0, 0, 255, 255])
    );

    // 2. `::placeholder` renders red glyph pixels (not black) inside `PhInput`.
    let ph_rect = s0.node(ph_id).unwrap().rect();
    let mut found_ph_red = false;
    for y in ((ph_rect.y + 2.0) as u32)..((ph_rect.bottom() - 2.0) as u32) {
        for x in ((ph_rect.x + 2.0) as u32)..((ph_rect.right() - 2.0) as u32) {
            let p = px0.at(x, y);
            if p[2] > 180 && p[1] < 80 && p[0] < 80 {
                found_ph_red = true;
            }
        }
    }
    assert!(found_ph_red, "::placeholder must paint red glyphs");

    // 3. Ancestor `selection:bg-[#00ff00] selection:text-[#ff0000]` paints green selection bg + red fg glyphs!
    let sel_rect = s0.node(sel_id).unwrap().rect();
    let mut found_sel_green = false;
    let mut found_sel_red = false;
    for y in ((sel_rect.y + 2.0) as u32)..((sel_rect.bottom() - 2.0) as u32) {
        for x in ((sel_rect.x + 2.0) as u32)..((sel_rect.right() - 2.0) as u32) {
            let p = px0.at(x, y);
            if p == bgra([0, 255, 0, 255]) {
                found_sel_green = true;
            }
            if p[2] > 180 && p[1] < 100 && p[0] < 80 {
                found_sel_red = true;
            }
        }
    }
    assert!(
        found_sel_green,
        "ancestor selection:bg must paint green selection background"
    );
    assert!(
        found_sel_red,
        "ancestor selection:text must paint red selected foreground glyphs"
    );

    // 4. Hover on PseudoHost flips `::before` from red to green incrementally & matches fresh build pixel-exact!
    let hover_env = test_env().with_hovered(Some(host_id));
    let hover_paths = InteractionPaths::new(vec![host_id], Vec::new(), Vec::new(), 1);
    let s1 =
        Scene::build_cached(&snap, viewport, &hover_env, &hover_paths, &mut cache).expect("s1");
    let (px1, stats1) = render_records(
        &context,
        &mut renderer,
        &s1,
        &mut paint_cache,
        format,
        280,
        180,
    );
    assert!(
        !stats1.full_rebuild(),
        "hovering ::before must diff incrementally via PaintKey"
    );
    assert_eq!(
        px1.at(
            (before.rect().x + 12.0) as u32,
            (before.rect().y + 12.0) as u32
        ),
        bgra([0, 255, 0, 255])
    );

    let mut fresh_cache = SceneCache::with_text_assets(assets).expect("fresh cache");
    let s1_fresh = Scene::build_cached(&snap, viewport, &hover_env, &hover_paths, &mut fresh_cache)
        .expect("fresh");
    let px1_fresh = render(&context, &s1_fresh, format, 280, 180);
    assert_eq!(
        px1.differing(&px1_fresh),
        Vec::new(),
        "incremental ::before hover render must match fresh render pixel-for-pixel"
    );
}

#[test]
fn s03_bg_clip_text_compositing_radial_neg_stops_tiles_icons_borders_and_pseudo_overflow() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let assets = TextAssets::new("Tuffy")
        .with_font(FontAsset::new(TUFFY))
        .with_system_fallback(false);

    #[component]
    fn EdgeFixShowcase() -> MountResult<MountPlan> {
        css! {
            .ov-host {
                display: flex;
                flex-direction: row;
                width: 80px;
                height: 24px;
                background-color: #ffffff;
            }
            .ov-host::before {
                content: "WWWWWWWWWWWW";
                display: block;
                width: 20px;
                height: 20px;
                overflow: hidden;
                white-space: nowrap;
                color: #ff0000;
                font-size: 16px;
            }
        }
        view! {
            <view style="display: flex; flex-direction: column; gap: 4px; width: 340px; height: 500px; background-color: #ffffff; padding: 6px">
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <text
                        aria:label="OpaqueBgClipText"
                        style="font-size: 28px; color: #00ff00; background-image: linear-gradient(90deg, #ff0000, #0000ff); background-clip: text"
                    >"MMM"</text>
                    <text
                        aria:label="StackedBgClipText"
                        style="font-size: 28px; color: transparent; background-color: #ff0000; background-image: linear-gradient(rgba(0, 0, 255, 0.5), rgba(0, 0, 255, 0.5)); background-clip: text"
                    >"MMM"</text>
                </view>
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <view
                        aria:label="CyclicBottomClip"
                        style="width: 60px; height: 40px; padding: 10px; background-color: #ff0000; background-image: linear-gradient(transparent, transparent), none, none; background-clip: content-box, border-box"
                    />
                    <view
                        aria:label="RadialNegStop"
                        style="width: 60px; height: 40px; background-image: radial-gradient(circle, #ff0000 -50%, #0000ff 150%)"
                    />
                    <view style="stroke: #0000ff; background-color: #ffffff; padding: 2px">
                        <icon aria:label="InheritedIcon" glyph={zenui_icons_lucide::CHECK} style="width: 24px; height: 24px" />
                    </view>
                    <icon
                        aria:label="NoStrokeIcon"
                        glyph={zenui_icons_lucide::CHECK}
                        style="width: 24px; height: 24px; color: #ff0000; stroke: none; background-color: #ffffff"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <button aria:label="TopRedBtn" class="border" style="width: 60px; height: 30px; background-color: #ffffff; border-top-color: #ff0000">"B"</button>
                    <view
                        aria:label="MixedDashedNotch"
                        style="width: 100px; height: 40px; background-color: #ffffff; border-top: 8px dashed #ff0000; border-left: 40px solid #0000ff; border-right: 40px solid #0000ff; border-bottom: 8px solid #00ff00"
                    />
                    <view aria:label="PseudoOverflow" class="ov-host" />
                </view>
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <view
                        aria:label="LegacyCoexistBorder"
                        class="border border-primary rounded-lg"
                        style="width: 60px; height: 30px; background-color: #ffffff; border-top-color: #ff0000; border-left-style: none; border-top-right-radius: 0px"
                    />
                </view>
                <view style="display: flex; flex-direction: row; background-color: #ffffff">
                    <view
                        aria:label="Repeat300"
                        style="width: 300px; height: 24px; background-image: linear-gradient(90deg, #ff0000, #fe0000); background-size: 1px 24px; background-repeat: repeat"
                    />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <EdgeFixShowcase /> }).expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(340.0, 500.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 340, 500);

    // 1. Opaque green foreground covers `background-clip: text` gradient.
    let op_rect = sc
        .node(snap.find_label("OpaqueBgClipText").unwrap().id())
        .unwrap()
        .rect();
    let mut found_green = false;
    let mut found_red_or_blue = false;
    for y in (op_rect.y as u32)..(op_rect.bottom() as u32) {
        for x in (op_rect.x as u32)..(op_rect.right() as u32) {
            let p = px.at(x, y);
            if p[1] > 200 && p[2] < 40 && p[0] < 40 {
                found_green = true;
            }
            if (p[2] > 180 && p[1] < 80) || (p[0] > 180 && p[1] < 80) {
                found_red_or_blue = true;
            }
        }
    }
    assert!(
        found_green,
        "opaque foreground must paint green glyphs over background-clip: text"
    );
    assert!(
        !found_red_or_blue,
        "background-clip: text gradient must not replace opaque foreground"
    );

    // 2. Stacked `background-color` + translucent gradient under `background-clip: text` blends to purple.
    let st_rect = sc
        .node(snap.find_label("StackedBgClipText").unwrap().id())
        .unwrap()
        .rect();
    let mut found_purple = false;
    for y in (st_rect.y as u32)..(st_rect.bottom() as u32) {
        for x in (st_rect.x as u32)..(st_rect.right() as u32) {
            let p = px.at(x, y);
            // Red + 50% blue => R ~128, G ~0, B ~128.
            if p[2] > 80 && p[0] > 80 && p[1] < 60 {
                found_purple = true;
            }
        }
    }
    assert!(
        found_purple,
        "stacked background-color + translucent gradient under background-clip: text must composite to purple"
    );

    // 3. Cyclic `bottom_clip` (3 images, 2 clips: content-box, border-box -> bottom idx 2 % 2 = content-box).
    let cy = sc
        .node(snap.find_label("CyclicBottomClip").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((cy.x + 4.0) as u32, (cy.y + 4.0) as u32),
        bgra([255, 255, 255, 255]),
        "padding area must stay unpainted when cyclic bottom_clip resolves to content-box"
    );
    assert_eq!(
        px.at((cy.x + 25.0) as u32, (cy.y + 20.0) as u32),
        bgra([255, 0, 0, 255]),
        "content area must paint red background-color"
    );

    // 4. Radial gradient negative stop interpolates at center (25% red -> blue => B > 40).
    let rad = sc
        .node(snap.find_label("RadialNegStop").unwrap().id())
        .unwrap()
        .rect();
    let center_px = px.at(
        (rad.x + rad.width * 0.5) as u32,
        (rad.y + rad.height * 0.5) as u32,
    );
    assert!(
        center_px[0] > 40 && center_px[2] > 140,
        "radial-gradient(-50% red, 150% blue) must interpolate at center, got {center_px:?}"
    );

    // 5. Inherited icon `stroke` paints blue; explicit `stroke: none` paints zero red pixels.
    let inherited_icon = sc
        .node(snap.find_label("InheritedIcon").unwrap().id())
        .unwrap()
        .rect();
    let mut found_inherited_blue = false;
    for y in (inherited_icon.y as u32)..(inherited_icon.bottom() as u32) {
        for x in (inherited_icon.x as u32)..(inherited_icon.right() as u32) {
            if px.at(x, y)[0] > 180 && px.at(x, y)[2] < 60 {
                found_inherited_blue = true;
            }
        }
    }
    assert!(
        found_inherited_blue,
        "inherited stroke color must paint check icon blue"
    );

    let none_ic = sc
        .node(snap.find_label("NoStrokeIcon").unwrap().id())
        .unwrap()
        .rect();
    for y in (none_ic.y as u32)..(none_ic.bottom() as u32) {
        for x in (none_ic.x as u32)..(none_ic.right() as u32) {
            let p = px.at(x, y);
            assert!(
                p[2] > 240 && p[1] > 240 && p[0] > 240,
                "explicit stroke: none must suppress icon stroke, found {p:?} at ({x},{y})"
            );
        }
    }

    // 6. Intrinsic-border `<button style="border-top-color: red">` must NOT leak red to bottom edge.
    let btn = sc
        .node(snap.find_label("TopRedBtn").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((btn.x + 30.0) as u32, btn.y as u32),
        bgra([255, 0, 0, 255]),
        "button top border must be red"
    );
    let btn_bottom = px.at((btn.x + 30.0) as u32, (btn.bottom() - 1.0) as u32);
    assert!(
        !(btn_bottom[2] > 200 && btn_bottom[1] < 40 && btn_bottom[0] < 40),
        "unwritten button bottom border must stay palette.border, not red: {btn_bottom:?}"
    );

    // 7. Mixed-width dashed border corner miter must not leave a white notch at (10, 1).
    let md = sc
        .node(snap.find_label("MixedDashedNotch").unwrap().id())
        .unwrap()
        .rect();
    let corner_px = px.at((md.x + 10.0) as u32, (md.y + 1.0) as u32);
    assert!(
        corner_px != bgra([255, 255, 255, 255]),
        "mixed-width top dashed border miter corner must not leave white notch"
    );

    // 8. Pseudo-element `overflow: hidden` clips overflowing text strictly to 20px box.
    let ov = sc
        .node(snap.find_label("PseudoOverflow").unwrap().id())
        .unwrap()
        .rect();
    let mut found_inside = false;
    let mut found_outside = false;
    for y in (ov.y as u32)..(ov.bottom() as u32) {
        for x in (ov.x as u32)..((ov.x + 20.0) as u32) {
            if px.at(x, y)[2] > 180 && px.at(x, y)[1] < 80 {
                found_inside = true;
            }
        }
        for x in ((ov.x + 24.0) as u32)..(ov.right() as u32) {
            if px.at(x, y)[2] > 180 && px.at(x, y)[1] < 80 {
                found_outside = true;
            }
        }
    }
    assert!(found_inside, "::before text must paint inside its 20px box");
    assert!(
        !found_outside,
        "::before overflow: hidden must clip overflowing text past 20px"
    );

    // 9. Tailwind `border border-accent` 叠加局部 inline 覆写 `border-top-color: red; border-left-style: none`。
    let lc = sc
        .node(snap.find_label("LegacyCoexistBorder").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((lc.x + 30.0) as u32, lc.y as u32),
        bgra([255, 0, 0, 255]),
        "coexistence top border must be red"
    );
    let lc_bottom = px.at((lc.x + 30.0) as u32, (lc.bottom() - 1.0) as u32);
    assert_eq!(
        lc_bottom,
        bgra(TEST_PALETTE.accent),
        "coexistence unwritten bottom border must keep legacy border-accent"
    );
    assert_eq!(
        px.at(lc.x as u32, lc.y as u32),
        bgra([255, 255, 255, 255]),
        "coexistence unwritten top-left corner must keep legacy rounded-lg (not clobbered to 0px)"
    );
    let tr_px = px.at((lc.right() - 1.0) as u32, lc.y as u32);
    assert!(
        tr_px[2] > 240 && tr_px[0] < 100,
        "coexistence border-top-right-radius: 0px must square the top-right corner miter (not white), got {tr_px:?}"
    );
    assert_eq!(
        px.at(lc.x as u32, (lc.y + 15.0) as u32),
        bgra([255, 255, 255, 255]),
        "coexistence border-left-style: none must suppress left border only"
    );

    // 10. Repeating 1px non-solid gradient tiles across 300px box (> 256!) paint past x=256.
    let rep = sc
        .node(snap.find_label("Repeat300").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        rep.width >= 299.5,
        "Repeat300 must not be shrunk below 300px: {rep:?}"
    );
    let rep_px = px.at((rep.x + 280.0) as u32, (rep.y + 12.0) as u32);
    assert!(
        rep_px[2] >= 250 && rep_px[1] == 0 && rep_px[0] == 0,
        "repeating 1px gradient tiles must paint beyond 256px, got {rep_px:?}"
    );
}

#[test]
fn s03_bg_stack_round_space_hint_p3_oblique_offscreen_shadow_and_caret_clip() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let assets = TextAssets::new("Tuffy")
        .with_font(FontAsset::new(TUFFY))
        .with_system_fallback(false);

    #[component]
    fn BgStackShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="position: relative; display: flex; flex-direction: column; gap: 6px; width: 360px; height: 420px; background-color: #ffffff; padding: 8px">
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff; padding-left: 60px">
                    <text
                        aria:label="MixedBgStack"
                        style="width: 80px; height: 36px; font-size: 24px; color: transparent; background-color: #ff0000; background-image: linear-gradient(#0000ff, #0000ff), none; background-clip: border-box, text"
                    >"MMM"</text>
                    <text
                        aria:label="OverflowNoRepeatText"
                        style="width: 24px; height: 32px; font-size: 24px; white-space: nowrap; color: transparent; background-image: linear-gradient(90deg, #ff0000, #ff0000); background-size: 20px 32px; background-repeat: no-repeat; background-clip: text"
                    >"MMMMMM"</text>
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <view
                        aria:label="RoundOriginBox"
                        style="width: 100px; height: 40px; border: 10px solid transparent; background-image: linear-gradient(90deg, #ff0000 0% 50%, #0000ff 50% 100%); background-size: 40px 40px; background-repeat: round"
                    />
                    <view
                        aria:label="HintFixupBox"
                        style="width: 100px; height: 40px; background-image: linear-gradient(90deg, #ff0000 20%, 80%, #0000ff 50%)"
                    />
                    <view
                        aria:label="EllipticalLegacyBox"
                        class="rounded-lg"
                        style="width: 60px; height: 40px; background-color: #0000ff; border-top-left-radius: 20px 10px"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <view
                        aria:label="GradP3SrgbStops"
                        style="width: 100px; height: 30px; background-image: linear-gradient(90deg in display-p3, #ff0000, #00ff00)"
                    />
                    <view
                        aria:label="GradDisplayP3"
                        style="width: 100px; height: 30px; background-image: linear-gradient(90deg in display-p3, color(display-p3 1 0 0), color(display-p3 0 1 0))"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <text aria:label="UprightGlyphs" style="font-size: 28px; color: #000000; background-color: #ffffff">"HHHH"</text>
                    <text aria:label="ObliqueGlyphs" style="font-size: 28px; font-style: oblique 25deg; color: #000000; background-color: #ffffff">"HHHH"</text>
                </view>
                <view style="display: flex; flex-direction: row; background-color: #ffffff">
                    <text-input
                        aria:label="ClippedCaretInput"
                        value="WWWWWWWWWWWW"
                        style="flex-grow: 0; width: 36px; min-width: 0; height: 28px; overflow: hidden; caret-color: #ff0000; background-color: #ffffff; color: #000000; border: 1px solid #888888"
                    />
                </view>
                <view style="display: flex; flex-direction: row; background-color: #ffffff">
                    <view
                        aria:label="Large1DRepeat"
                        style="width: 300px; height: 24px; background-image: linear-gradient(90deg, #ff0000, #fe0000); background-size: 1px 1px; background-repeat: repeat"
                    />
                </view>
                <view
                    aria:label="OffscreenShadow"
                    style="position: absolute; left: -50px; top: 8px; width: 40px; height: 24px; box-shadow: 70px 0 0 #ff0000"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <BgStackShowcase /> }).expect("mount");
    app.focus("ClippedCaretInput").expect("focus caret input");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(360.0, 420.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 360, 420);

    // 1. Offscreen element's outer box-shadow still renders inside the viewport (`left:-50 + offset:70 = x:20..60`).
    assert_eq!(
        px.at(30, 18),
        bgra([255, 0, 0, 255]),
        "offscreen box with onscreen box-shadow must not be culled"
    );

    // 2. Mixed `background-clip: border-box, text` preserves CSS layer order: top blue covers bottom text-clipped red.
    let mb = sc
        .node(snap.find_label("MixedBgStack").unwrap().id())
        .unwrap()
        .rect();
    for y in (mb.y as u32)..(mb.bottom() as u32) {
        for x in (mb.x as u32)..(mb.right() as u32) {
            let p = px.at(x, y);
            assert!(
                p[0] > 240 && p[2] < 20 && p[1] < 20,
                "opaque top border-box blue layer must cover lower text-clipped red at ({x},{y}), got {p:?}"
            );
        }
    }

    // 3. `background-clip: text` with `no-repeat` 20px tile does NOT bleed onto overflowing glyphs past x=24.
    let ovt = sc
        .node(snap.find_label("OverflowNoRepeatText").unwrap().id())
        .unwrap()
        .rect();
    let mut found_inside_red = false;
    let mut found_outside_red = false;
    for y in (ovt.y as u32)..(ovt.bottom() as u32) {
        for x in (ovt.x as u32)..((ovt.x + 20.0) as u32) {
            if px.at(x, y)[2] > 180 && px.at(x, y)[0] < 60 {
                found_inside_red = true;
            }
        }
        for x in ((ovt.x + 24.0) as u32)..((ovt.x + 70.0) as u32) {
            if px.at(x, y)[2] > 180 && px.at(x, y)[0] < 60 {
                found_outside_red = true;
            }
        }
    }
    assert!(
        found_inside_red,
        "no-repeat background-clip: text must paint glyphs inside the 20px tile"
    );
    assert!(
        !found_outside_red,
        "no-repeat background-clip: text must not bleed gradient onto overflowing glyphs"
    );

    // 4. `background-repeat: round` measures against 80px `padding-box` (`origin_rect`), yielding 2 tiles of 40px:
    //    tile 0 = [10..50) (red 10..30, blue 30..50), tile 1 = [50..90) (red 50..70, blue 70..90).
    let rb = sc
        .node(snap.find_label("RoundOriginBox").unwrap().id())
        .unwrap()
        .rect();
    let r_mid_y = (rb.y + 20.0) as u32;
    assert_eq!(
        px.at((rb.x + 15.0) as u32, r_mid_y),
        bgra([255, 0, 0, 255]),
        "round tile 0 left half must be red"
    );
    assert_eq!(
        px.at((rb.x + 35.0) as u32, r_mid_y),
        bgra([0, 0, 255, 255]),
        "round tile 0 right half must be blue"
    );
    assert_eq!(
        px.at((rb.x + 55.0) as u32, r_mid_y),
        bgra([255, 0, 0, 255]),
        "round tile 1 left half must be red (proving 80px origin_rect, not 100px clip_rect)"
    );
    assert_eq!(
        px.at((rb.x + 75.0) as u32, r_mid_y),
        bgra([0, 0, 255, 255]),
        "round tile 1 right half must be blue"
    );

    // 5. Transition hint fix-up: `red 20%, 80%, blue 50%` clamps blue from 50% to 80%, so x=60% stays pure red.
    let hb = sc
        .node(snap.find_label("HintFixupBox").unwrap().id())
        .unwrap()
        .rect();
    let h60 = px.at((hb.x + 60.0) as u32, (hb.y + 20.0) as u32);
    assert!(
        h60[2] > 240 && h60[0] < 20,
        "transition hint 80% must clamp following 50% stop to 80%, got {h60:?} at 60%"
    );

    // 6. Legacy `rounded-lg` + single-corner elliptical `border-top-left-radius: 20px 10px` keeps rounded bottom-right corner.
    let el = sc
        .node(snap.find_label("EllipticalLegacyBox").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((el.right() - 1.0) as u32, (el.bottom() - 1.0) as u32),
        bgra([255, 255, 255, 255]),
        "untouched bottom-right corner must retain legacy rounded-lg Y-radius (not flattened to 0px)"
    );

    // 7. Lossless wide-gamut `color(display-p3 ...)` stops differ from sRGB-clipped `#ff0000/#00ff00`
    //    even when both gradients interpolate `in display-p3` (would be byte-identical under lossy sRGB8 stops).
    let gs = sc
        .node(snap.find_label("GradP3SrgbStops").unwrap().id())
        .unwrap()
        .rect();
    let gp = sc
        .node(snap.find_label("GradDisplayP3").unwrap().id())
        .unwrap()
        .rect();
    let mid_srgb_stops = px.at((gs.x + 50.0) as u32, (gs.y + 15.0) as u32);
    let mid_p3_stops = px.at((gp.x + 50.0) as u32, (gp.y + 15.0) as u32);
    assert_ne!(
        mid_srgb_stops, mid_p3_stops,
        "lossless display-p3 stops must produce a distinct midpoint from sRGB-clipped stops inside `in display-p3`: srgb_stops={mid_srgb_stops:?} p3_stops={mid_p3_stops:?}"
    );

    // 8. `font-style: oblique 25deg` actually slants glyphs on upright-only Tuffy font.
    let up = sc
        .node(snap.find_label("UprightGlyphs").unwrap().id())
        .unwrap()
        .rect();
    let ob = sc
        .node(snap.find_label("ObliqueGlyphs").unwrap().id())
        .unwrap()
        .rect();
    let cmp_w = (up.width.min(ob.width) as u32).max(1);
    let cmp_h = (up.height.min(ob.height) as u32).max(1);
    let mut diff_pixels = 0usize;
    for dy in 0..cmp_h {
        for dx in 0..cmp_w {
            if px.at(up.x as u32 + dx, up.y as u32 + dy)
                != px.at(ob.x as u32 + dx, ob.y as u32 + dy)
            {
                diff_pixels += 1;
            }
        }
    }
    assert!(
        diff_pixels > 20,
        "oblique 25deg must render slanted glyphs distinct from upright text (diff={diff_pixels})"
    );

    // 9. Focused input with `overflow: hidden` clips the caret strictly inside its padding box.
    let ci = sc
        .node(snap.find_label("ClippedCaretInput").unwrap().id())
        .unwrap()
        .rect();
    assert!(
        ci.width <= 37.0,
        "ClippedCaretInput must stay 36px wide so text & caret overflow: {ci:?}"
    );
    for y in (ci.y as u32)..(ci.bottom() as u32) {
        for x in ((ci.right() + 1.0) as u32)..((ci.right() + 120.0).min(360.0) as u32) {
            let p = px.at(x, y);
            assert!(
                !(p[2] > 200 && p[1] < 40 && p[0] < 40),
                "caret must be clipped by element's own overflow: hidden, found red caret pixel {p:?} at ({x},{y})"
            );
        }
    }

    // 10. 1px x 1px non-solid horizontal linear gradient across 300px box paints completely via 1D GPU Repeat coalescing.
    let l1d = sc
        .node(snap.find_label("Large1DRepeat").unwrap().id())
        .unwrap()
        .rect();
    let p_end = px.at((l1d.x + 290.0) as u32, (l1d.y + 12.0) as u32);
    assert!(
        p_end[2] >= 250 && p_end[1] == 0 && p_end[0] == 0,
        "1D coalesced 1x1 repeating linear gradient must paint completely past x=290, got {p_end:?}"
    );
}

#[test]
fn s03_gradient_hard_stops_subpixel_projection_dashed_and_offscreen_input() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let assets = TextAssets::new("Tuffy")
        .with_font(FontAsset::new(TUFFY))
        .with_system_fallback(false);

    #[component]
    fn HardStopAndDashedShowcase() -> MountResult<MountPlan> {
        let input_val = signal(String::from("HHHH"));
        let empty_val = signal(String::new());
        view! {
            <view style="position: relative; width: 260px; height: 320px; background-color: #ffffff; display: flex; flex-direction: column; gap: 6px; padding: 6px">
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <view
                        aria:label="LinearNegHardStop"
                        style="width: 80px; height: 24px; background-image: linear-gradient(90deg, #ff0000 -20%, #ff0000 0%, #0000ff 0%, #0000ff 100%); background-repeat: repeat"
                    />
                    <view
                        aria:label="RadialNegHardStop"
                        style="width: 80px; height: 24px; background-image: radial-gradient(circle, #ff0000 -20%, #ff0000 0%, #0000ff 0%, #0000ff 100%)"
                    />
                </view>
                <view
                    aria:label="OneAxisSubpixelDiag"
                    style="width: 100px; height: 20px; background-image: linear-gradient(45deg, #ff0000, #0000ff); background-size: 100px 0.1px; background-repeat: repeat"
                />
                <view
                    aria:label="SubpixelRepeatingLinear"
                    style="width: 200px; height: 20px; background-image: repeating-linear-gradient(90deg, #ff0000 0%, #0000ff 100%); background-size: 0.02px 20px; background-repeat: repeat"
                />
                <view
                    aria:label="SubpixelRepeatXRadial"
                    style="width: 200px; height: 40px; background-image: radial-gradient(circle, #ff0000, #0000ff); background-size: 0.02px 40px; background-repeat: repeat-x"
                />
                <view
                    aria:label="SubpixelRepeatingPeriodAvg"
                    style="width: 80px; height: 20px; background-image: repeating-radial-gradient(#ff0000 0%, #0000ff 10%); background-size: 0.02px 0.02px; background-repeat: repeat"
                />
                <view
                    aria:label="DashedBorderButt"
                    style="width: 120px; height: 24px; background-color: #ffffff; border-top: 6px dashed #0000ff"
                />
                <text-input
                    aria:label="OffscreenShadowInput"
                    value={input_val}
                    style="position: absolute; left: -90px; top: 210px; width: 70px; height: 32px; font-size: 24px; color: transparent; text-shadow: 110px 0 0 #ff0000"
                />
                <text-input
                    aria:label="OffscreenPlaceholderInput"
                    value={empty_val}
                    placeholder="HHHH"
                    class="placeholder:text-transparent placeholder:text-shadow-[110px_0_0_#00ff00]"
                    style="position: absolute; left: -90px; top: 256px; width: 70px; height: 32px; font-size: 24px"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <HardStopAndDashedShowcase /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(260.0, 320.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 260, 320);

    // 1. Negative stop followed by 0% hard stop (`red -20%, red 0%, blue 0%, blue 100%`) paints pure blue.
    for label in ["LinearNegHardStop", "RadialNegHardStop"] {
        let r = sc
            .node(snap.find_label(label).unwrap().id())
            .unwrap()
            .rect();
        let p = px.at((r.x + 12.0) as u32, (r.y + 12.0) as u32);
        assert!(
            p[0] > 240 && p[2] < 15 && p[1] < 15,
            "{label} must preserve right-limit blue after negative+0% hard stop, got {p:?}"
        );
    }

    // 2. One-axis sub-pixel diagonal tile (`100px x 0.1px`) preserves horizontal red -> blue gradient.
    let diag = sc
        .node(snap.find_label("OneAxisSubpixelDiag").unwrap().id())
        .unwrap()
        .rect();
    let d_left = px.at((diag.x + 4.0) as u32, (diag.y + 10.0) as u32);
    let d_right = px.at((diag.x + 96.0) as u32, (diag.y + 10.0) as u32);
    assert!(
        d_left[2] > 220 && d_left[0] < 40,
        "one-axis subpixel diagonal tile left edge must remain red, got {d_left:?}"
    );
    assert!(
        d_right[0] > 220 && d_right[2] < 40,
        "one-axis subpixel diagonal tile right edge must remain blue, got {d_right:?}"
    );

    // 3. Sub-pixel axis-aligned `repeating-linear-gradient` (`0.02px x 20px`) covers full 200px width (no 81.92px cutoff).
    let rep_lin = sc
        .node(snap.find_label("SubpixelRepeatingLinear").unwrap().id())
        .unwrap()
        .rect();
    let p_far = px.at((rep_lin.x + 190.0) as u32, (rep_lin.y + 10.0) as u32);
    assert!(
        p_far[2] > 90 && p_far[0] > 90 && p_far[1] < 20,
        "sub-pixel repeating linear gradient must fill past x=190 with purple average, got {p_far:?}"
    );

    // 4. Single-axis `repeat-x` sub-pixel radial (`0.02px x 40px`) covers full 200px width AND preserves Y variation.
    let rep_rad = sc
        .node(snap.find_label("SubpixelRepeatXRadial").unwrap().id())
        .unwrap()
        .rect();
    let r_mid = px.at((rep_rad.x + 190.0) as u32, (rep_rad.y + 20.0) as u32);
    let r_top = px.at((rep_rad.x + 190.0) as u32, (rep_rad.y + 2.0) as u32);
    assert!(
        r_mid[2] > 200 && r_mid[0] < 60,
        "repeat-x subpixel radial center at x=190 must stay red, got {r_mid:?}"
    );
    assert!(
        r_top[0] > 180 && r_top[2] < 90,
        "repeat-x subpixel radial top edge at x=190 must stay blue, got {r_top:?}"
    );

    // 5. Sub-pixel `repeating-radial-gradient(red 0%, blue 10%)` averages across `[0, 0.1]` period (balanced purple, not pure blue).
    let avg_box = sc
        .node(snap.find_label("SubpixelRepeatingPeriodAvg").unwrap().id())
        .unwrap()
        .rect();
    let p_avg = px.at((avg_box.x + 40.0) as u32, (avg_box.y + 10.0) as u32);
    assert!(
        p_avg[2] > 95 && p_avg[0] > 95 && p_avg[1] < 20,
        "repeating gradient sub-pixel average must sample active period [0, 0.1], got {p_avg:?}"
    );

    // 6. Dashed border uses `Cap::Butt`: `w=6` yields `2w=12px` white gaps (vs `6px` under default round caps).
    let db = sc
        .node(snap.find_label("DashedBorderButt").unwrap().id())
        .unwrap()
        .rect();
    let mut max_white_run = 0usize;
    let mut cur_white_run = 0usize;
    let y_mid = (db.y + 3.0) as u32;
    for x in ((db.x + 10.0) as u32)..((db.right() - 10.0) as u32) {
        let p = px.at(x, y_mid);
        if p[2] > 240 && p[1] > 240 && p[0] > 240 {
            cur_white_run += 1;
            max_white_run = max_white_run.max(cur_white_run);
        } else {
            cur_white_run = 0;
        }
    }
    assert!(
        max_white_run >= 10,
        "dashed border with Cap::Butt must leave >=10px gaps for 6px stroke, got {max_white_run}px"
    );

    // 7. Offscreen `<text-input>` and `::placeholder` with onscreen `text-shadow` still shape and paint into viewport.
    let mut found_input_red = false;
    for y in 205..250 {
        for x in 10..110 {
            let p = px.at(x, y);
            if p[2] > 180 && p[1] < 60 && p[0] < 60 {
                found_input_red = true;
            }
        }
    }
    assert!(
        found_input_red,
        "offscreen text-input with onscreen red text-shadow must not be culled before shaping"
    );
    let mut found_ph_green = false;
    for y in 250..300 {
        for x in 10..110 {
            let p = px.at(x, y);
            if p[1] > 180 && p[2] < 60 && p[0] < 60 {
                found_ph_green = true;
            }
        }
    }
    assert!(
        found_ph_green,
        "offscreen empty text-input with ::placeholder onscreen green text-shadow must not be culled before shaping"
    );
}

#[test]
fn s03_polar_longer_hue_exact_subpixel_projection_oblique90_shadow_blur_and_radii() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let assets = TextAssets::new("Tuffy")
        .with_font(FontAsset::new(TUFFY))
        .with_system_fallback(false);

    #[component]
    fn PolarHueAndShadowShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="position: relative; width: 340px; height: 420px; background-color: #ffffff; display: flex; flex-direction: column; gap: 6px; padding: 6px">
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <view
                        aria:label="LongerHueClip"
                        style="width: 80px; height: 24px; background-image: linear-gradient(90deg in hsl longer hue, #ff0000 -50%, #0000ff 150%)"
                    />
                    <view
                        aria:label="LongerHueHint"
                        style="width: 80px; height: 24px; background-image: linear-gradient(90deg in hsl longer hue, #ff0000 0%, 25%, #0000ff 100%); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="LongerHuePad"
                        style="width: 80px; height: 24px; background-image: linear-gradient(90deg in hsl longer hue, #ff0000 30%, #0000ff 70%); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="LongerHueRadial"
                        style="width: 60px; height: 60px; background-image: radial-gradient(circle in hsl longer hue, #ff0000 -50%, #0000ff 50%); background-repeat: no-repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <view
                        aria:label="DiagHardStop37"
                        style="width: 100px; height: 20px; background-image: linear-gradient(45deg, #ff0000 37%, #0000ff 37%); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="DiagRepeating5Pct"
                        style="width: 100px; height: 20px; background-image: repeating-linear-gradient(45deg, #ff0000 0%, #0000ff 5%); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="RepeatingLargePeriodSubpixel"
                        style="width: 80px; height: 20px; background-image: repeating-linear-gradient(90deg, #ff0000 0px, #ff0000 5px, #0000ff 5px, #0000ff 10px); background-size: 0.2px 20px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 6px; background-color: #ffffff">
                    <view
                        aria:label="DiagP3Ref"
                        style="width: 100px; height: 20px; background-image: linear-gradient(45deg in display-p3, color(display-p3 1 0 0), color(display-p3 0 1 0)); background-size: 100px 20px; background-repeat: no-repeat"
                    />
                    <view
                        aria:label="DiagP3Subpixel"
                        style="width: 100px; height: 20px; background-image: linear-gradient(45deg in display-p3, color(display-p3 1 0 0), color(display-p3 0 1 0)); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="DiagP3SrgbStopsSubpixel"
                        style="width: 100px; height: 20px; background-image: linear-gradient(45deg in display-p3, #ff0000, #00ff00); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 12px; background-color: #ffffff; padding: 24px">
                    <view
                        aria:label="RoundedTFull"
                        style="width: 160px; height: 80px; background-color: #ff0000; border-top-left-radius: 9999px; border-top-right-radius: 9999px"
                    />
                    <view
                        aria:label="CubicShadowSpread"
                        style="width: 60px; height: 60px; background-color: #ffffff; border-radius: 1px; box-shadow: 0 0 0 20px #ff0000"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 10px; background-color: #ffffff">
                    <text
                        aria:label="HugeBlurText"
                        style="font-size: 20px; color: #000000; text-shadow: 0 0 2000px #ff0000"
                    >"X"</text>
                    <view
                        aria:label="HugeBlurOuterBox"
                        style="width: 40px; height: 24px; background-color: #ffffff; border-top-left-radius: 10px; box-shadow: 0 0 2000px #00ff00"
                    />
                    <view
                        aria:label="HugeBlurInsetBox"
                        style="width: 40px; height: 24px; background-color: #ffffff; border-top-left-radius: 10px; box-shadow: inset 0 0 2000px #0000ff"
                    />
                </view>
                <view style="display: flex; flex-direction: row; padding-left: 220px; background-color: #ffffff">
                    <text
                        aria:label="ObliqueNeg90"
                        style="font-size: 18px; font-style: oblique -90deg; color: #000000"
                    >"A"</text>
                </view>
                <text
                    aria:label="OffscreenOblique90Shadow"
                    style="position: absolute; left: -80px; top: 340px; width: 60px; height: 32px; font-size: 24px; font-style: oblique 90deg; color: transparent; text-shadow: 110px 0 0 #ff0000"
                >"HH"</text>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <PolarHueAndShadowShowcase /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(340.0, 420.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    // Must render without `IntermediateTextureError::TooLarge` even with `blur: 2000px` on all 3 filter paths!
    let px = render(&context, &sc, format, 340, 420);

    // 1. Polar `in hsl longer hue`: clipped repeat, color hint, pad region, and negative-stop radial.
    let lh_clip = sc
        .node(snap.find_label("LongerHueClip").unwrap().id())
        .unwrap()
        .rect();
    let p_clip = px.at((lh_clip.x + 40.0) as u32, (lh_clip.y + 12.0) as u32);
    assert!(
        p_clip[1] > 230 && p_clip[2] < 25 && p_clip[0] < 25,
        "longer-hue clipped repeat midpoint must be pure green (not magenta), got {p_clip:?}"
    );

    let lh_hint = sc
        .node(snap.find_label("LongerHueHint").unwrap().id())
        .unwrap()
        .rect();
    let p_hint = px.at((lh_hint.x + 5.0) as u32, (lh_hint.y + 12.0) as u32);
    assert!(
        p_hint[2] > 220 && p_hint[1] > 140 && p_hint[0] < 35,
        "longer-hue 25% hint at 6.25% must stay warm yellow-orange along forward arc (not blue), got {p_hint:?}"
    );

    let lh_pad = sc
        .node(snap.find_label("LongerHuePad").unwrap().id())
        .unwrap()
        .rect();
    let p_pad = px.at((lh_pad.x + 12.0) as u32, (lh_pad.y + 12.0) as u32);
    assert!(
        p_pad[2] > 240 && p_pad[1] < 15 && p_pad[0] < 15,
        "longer-hue 30%..70% left pad region must be solid red (not 360deg rainbow), got {p_pad:?}"
    );

    let lh_rad = sc
        .node(snap.find_label("LongerHueRadial").unwrap().id())
        .unwrap()
        .rect();
    // Farthest corner of 60x60 box from center (30,30) is sqrt(30^2+30^2) ≈ 42.43px; r = 25% ≈ 10.6px from center.
    let p_rad = px.at((lh_rad.x + 41.0) as u32, (lh_rad.y + 30.0) as u32);
    assert!(
        p_rad[1] > 180 && p_rad[0] > 180 && p_rad[2] < 50,
        "longer-hue negative-stop radial at r=25% must be cyan (not red), got {p_rad:?}"
    );

    // 2. Exact analytical 1D projection for diagonal linear gradients: razor-sharp 37% hard stop,
    //    exact 5% repeating period, and lossless wide-gamut `in display-p3` parity.
    let hs37 = sc
        .node(snap.find_label("DiagHardStop37").unwrap().id())
        .unwrap()
        .rect();
    let hs_before = px.at((hs37.x + 36.0) as u32, (hs37.y + 10.0) as u32);
    let hs_after = px.at((hs37.x + 38.0) as u32, (hs37.y + 10.0) as u32);
    assert!(
        hs_before[2] > 240 && hs_before[0] < 15,
        "diagonal 37% hard stop at x=36px must remain pure red, got {hs_before:?}"
    );
    assert!(
        hs_after[0] > 240 && hs_after[2] < 15,
        "diagonal 37% hard stop at x=38px must remain pure blue, got {hs_after:?}"
    );

    let rep5 = sc
        .node(snap.find_label("DiagRepeating5Pct").unwrap().id())
        .unwrap()
        .rect();
    let p_rep5 = px.at((rep5.x + 10.0) as u32, (rep5.y + 10.0) as u32);
    assert!(
        p_rep5[2] > 170 && p_rep5[0] < 90,
        "diagonal 5% repeating subpixel projection at x=10px (phase ~0) must stay red-dominant, got {p_rep5:?}"
    );

    let p3_ref = sc
        .node(snap.find_label("DiagP3Ref").unwrap().id())
        .unwrap()
        .rect();
    let p3_sub = sc
        .node(snap.find_label("DiagP3Subpixel").unwrap().id())
        .unwrap()
        .rect();
    let p3_srgb_sub = sc
        .node(snap.find_label("DiagP3SrgbStopsSubpixel").unwrap().id())
        .unwrap()
        .rect();
    let center_p3_ref = px.at((p3_ref.x + 50.0) as u32, (p3_ref.y + 10.0) as u32);
    let center_p3_sub = px.at((p3_sub.x + 50.0) as u32, (p3_sub.y + 10.0) as u32);
    for ch in 0..4 {
        // 亚像素 1D 投影 LUT 误差（<= 2 LSB）与场景空间 IGN TPDF 抖动（不同坐标 ±0.5 LSB）叠加允许 <= 3 LSB。
        assert!(
            center_p3_ref[ch].abs_diff(center_p3_sub[ch]) <= 3,
            "projected display-p3 diagonal gradient midpoint must match non-projected reference: ref={center_p3_ref:?} sub={center_p3_sub:?}"
        );
    }
    let mid_p3_sub = px.at((p3_sub.x + 37.0) as u32, (p3_sub.y + 10.0) as u32);
    let mid_srgb_sub = px.at((p3_srgb_sub.x + 37.0) as u32, (p3_srgb_sub.y + 10.0) as u32);
    assert_ne!(
        mid_p3_sub, mid_srgb_sub,
        "projected display-p3 diagonal gradient must preserve lossless wide-gamut stops vs sRGB stops at x=37: p3={mid_p3_sub:?} srgb={mid_srgb_sub:?}"
    );

    // 3. Repeating sub-pixel gradient whose period (10px) exceeds tile width (0.2px) renders pure red (tile domain [0, 1]).
    let large_per = sc
        .node(
            snap.find_label("RepeatingLargePeriodSubpixel")
                .unwrap()
                .id(),
        )
        .unwrap()
        .rect();
    let p_large = px.at((large_per.x + 40.0) as u32, (large_per.y + 10.0) as u32);
    assert!(
        p_large[2] > 240 && p_large[0] < 15 && p_large[1] < 15,
        "subpixel repeating gradient with period > tile size must sample only tile domain [0, 1] (pure red), got {p_large:?}"
    );

    // 4. Partial `rounded-t-full` (160x80) scales to full 80px semicircular arch (not prematurely capped to 40px).
    let rtf = sc
        .node(snap.find_label("RoundedTFull").unwrap().id())
        .unwrap()
        .rect();
    // At (16, 16) from top-left: distance to (80, 80) is sqrt(64^2+64^2)=90.5 > 80 (outside 80px arch -> white),
    // whereas distance to (40, 40) is sqrt(24^2+24^2)=33.9 < 40 (would have been red under buggy 40px cap!).
    let p_arch = px.at((rtf.x + 16.0) as u32, (rtf.y + 16.0) as u32);
    assert_eq!(
        p_arch,
        bgra([255, 255, 255, 255]),
        "rounded-t-full 160x80 must produce 80px top corner radius (white at +16,+16), got {p_arch:?}"
    );

    // 5. Cubic shadow corner expansion (`r=1, spread=20` => `r_shadow ≈ 3.85px`, not `21px`):
    //    Point (+2, +2) inside the shadow's top-left corner (`box.x - 18, box.y - 18`) is inside r=3.85px corner -> red!
    //    (Under buggy r=21px, corner inset is 21*(1-sqrt(2)/2) ≈ 6.15px, so (+2,+2) was white!)
    let cs = sc
        .node(snap.find_label("CubicShadowSpread").unwrap().id())
        .unwrap()
        .rect();
    let p_cubic = px.at((cs.x - 18.0) as u32, (cs.y - 18.0) as u32);
    assert!(
        p_cubic[2] > 240 && p_cubic[0] < 15 && p_cubic[1] < 15,
        "shadow with r=1px spread=20px must use CSS cubic radius ~3.85px (red at corner+2,+2), got {p_cubic:?}"
    );

    // 6. Offscreen `font-style: oblique 90deg` with onscreen `text-shadow` still computes positive bounds & paints red shadow!
    let ob90_el = sc
        .node(snap.find_label("OffscreenOblique90Shadow").unwrap().id())
        .unwrap();
    assert!(
        ob90_el.paint_bounds().width > 0.0 && ob90_el.paint_bounds().height > 0.0,
        "oblique 90deg paint_bounds must remain strictly positive (not inverted by negative f32 tan(90deg)): {:?}",
        ob90_el.paint_bounds()
    );
    assert!(
        !ob90_el.text().is_empty(),
        "offscreen oblique 90deg text with onscreen shadow must still shape runs"
    );
    let mut found_ob90_red = false;
    for y in 330..395 {
        for x in 0..340 {
            let p = px.at(x, y);
            if p[2] > 180 && p[1] < 60 && p[0] < 60 {
                found_ob90_red = true;
            }
        }
    }
    assert!(
        found_ob90_red,
        "offscreen oblique 90deg text with onscreen red text-shadow must clamp skew and paint visible red pixels (paint_bounds={:?})",
        ob90_el.paint_bounds(),
    );

    // 7. Non-vacuous check on HugeBlurInsetBox: inset blur must actually paint solid blue inside
    //    without bleeding outside its padding box!
    let huge_in = sc
        .node(snap.find_label("HugeBlurInsetBox").unwrap().id())
        .unwrap()
        .rect();
    let p_huge_in = px.at((huge_in.x + 20.0) as u32, (huge_in.y + 12.0) as u32);
    assert!(
        p_huge_in[0] > 200 && p_huge_in[1] < 40 && p_huge_in[2] < 40,
        "HugeBlurInsetBox must paint strong blue inset blur inside (not vanish), got {p_huge_in:?}"
    );
    let p_huge_out = px.at((huge_in.x - 2.0) as u32, (huge_in.y + 12.0) as u32);
    assert_eq!(
        p_huge_out,
        bgra([255, 255, 255, 255]),
        "HugeBlurInsetBox must not bleed outside padding box, got {p_huge_out:?}"
    );
}

#[test]
fn s03_filtered_shadow_clipping_wide_bg_clip_text_subpixel_gradients_and_thick_borders() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let assets = TextAssets::new("Tuffy")
        .with_font(FontAsset::new(TUFFY))
        .with_system_fallback(false);

    #[component]
    fn FilteredShadowAndClipShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="position: relative; width: 460px; height: 520px; background-color: #ffffff; display: flex; flex-direction: column; gap: 16px; padding: 18px">
                <view style="display: flex; flex-direction: row; gap: 44px; background-color: #ffffff; padding: 8px">
                    <view
                        aria:label="NonUniformOuterZero"
                        style="width: 40px; height: 40px; background-color: transparent; border-top-left-radius: 10px; box-shadow: 0 0 12px #00ff00"
                    />
                    <view
                        aria:label="NonUniformOuterOffset"
                        style="width: 40px; height: 40px; background-color: transparent; border-top-left-radius: 10px; box-shadow: 12px 0 12px #00ff00"
                    />
                    <view
                        aria:label="NonUniformInsetZero"
                        style="width: 60px; height: 60px; background-color: #ffffff; border-top-left-radius: 12px; box-shadow: inset 0 0 12px #0000ff"
                    />
                    <view
                        aria:label="NonUniformInsetOffset"
                        style="width: 60px; height: 60px; background-color: #ffffff; border-top-left-radius: 12px; box-shadow: inset 10px 10px 12px #0000ff"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 24px; background-color: #ffffff">
                    <view
                        aria:label="OverflowClipParent"
                        style="width: 80px; height: 40px; overflow: hidden; background-color: #ffffff; display: flex; flex-direction: row; justify-content: flex-end; align-items: center; gap: 4px"
                    >
                        <view
                            aria:label="ClippedBoxShadowChild"
                            style="width: 24px; height: 24px; background-color: #ffffff; border-top-left-radius: 6px; box-shadow: 0 0 16px #00ff00"
                        />
                        <text
                            aria:label="ClippedTextShadowChild"
                            style="font-size: 20px; color: #000000; text-shadow: 0 0 16px #ff0000"
                        >"W"</text>
                    </view>
                    <text
                        aria:label="SelfOverflowTextShadow"
                        style="width: 28px; height: 28px; overflow: hidden; font-size: 22px; color: #000000; text-shadow: 0 0 16px #0000ff"
                    >"WW"</text>
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <view
                        aria:label="P3OklchLonger"
                        style="width: 80px; height: 20px; background-image: linear-gradient(90deg in oklch longer hue, color(display-p3 1 0 0), color(display-p3 0 1 0)); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="SrgbOklchLonger"
                        style="width: 80px; height: 20px; background-image: linear-gradient(90deg in oklch longer hue, #ff0000, #00ff00); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="SubpixelRadialInc"
                        style="width: 100px; height: 20px; background-image: radial-gradient(circle in hsl increasing hue, hsl(0 100% 50%), hsl(120 100% 50%)); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="SubpixelRadial25Hard"
                        style="width: 100px; height: 20px; background-image: radial-gradient(circle, #ff0000 25%, #0000ff 25%); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <view
                        aria:label="OffTileRadialRep"
                        style="width: 100px; height: 20px; background-image: repeating-radial-gradient(circle 10px at -1000px 50%, #ff0000 0%, #ff0000 50%, #0000ff 50%, #0000ff 100%); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="OffTileConicRep"
                        style="width: 100px; height: 20px; background-image: repeating-conic-gradient(at 50px -5000px, #ff0000 0deg, #ff0000 0.5deg, #0000ff 0.5deg, #0000ff 1deg); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="CollinearConicH"
                        style="width: 100px; height: 20px; background-image: conic-gradient(#ff0000 0deg, #ff0000 90deg, #0000ff 90deg, #0000ff 360deg); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="CollinearConicV"
                        style="width: 20px; height: 60px; background-image: conic-gradient(#ff0000, #0000ff); background-size: 0.1px 60px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <view
                        aria:label="Subpixel2DRadialSmallR"
                        style="width: 40px; height: 24px; background-image: repeating-radial-gradient(circle 0.01px, #ff0000 0%, #ff0000 100%, #0000ff 100%, #0000ff 200%); background-size: 0.4px 0.4px; background-repeat: repeat"
                    />
                    <view
                        aria:label="ExtremeHint1Pct"
                        style="width: 200px; height: 24px; background-image: linear-gradient(90deg, #ff0000 0%, 1%, #0000ff 100%); background-repeat: no-repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 16px; background-color: #ffffff">
                    <view
                        aria:label="ThickTopBorder"
                        style="width: 100px; height: 40px; box-sizing: border-box; background-color: #ffffff; border-top: 30px solid #ff0000; border-right: 0; border-bottom: 0; border-left: 0"
                    />
                    <view
                        aria:label="AsymTopBottomBorder"
                        style="width: 100px; height: 40px; box-sizing: border-box; background-color: #ffffff; border-top: 30px solid #ff0000; border-right: 0; border-bottom: 10px solid #0000ff; border-left: 0"
                    />
                    <view
                        aria:label="CssTriangleBorder"
                        style="width: 40px; height: 40px; box-sizing: border-box; background-color: transparent; border-top: 0; border-left: 20px solid transparent; border-right: 20px solid transparent; border-bottom: 40px solid #ff0000"
                    />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <FilteredShadowAndClipShowcase /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::with_text_assets(assets.clone()).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(460.0, 520.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 460, 520);

    // 1. Non-uniform blurred outer shadow (offset=0, transparent bg): visible green outside, ZERO inward bleed!
    let o0 = sc
        .node(snap.find_label("NonUniformOuterZero").unwrap().id())
        .unwrap()
        .rect();
    let o0_left = px.at((o0.x - 3.0) as u32, (o0.y + 20.0) as u32);
    let o0_right = px.at((o0.right() + 3.0) as u32, (o0.y + 20.0) as u32);
    assert!(
        o0_left[1] > 200 && o0_left[2] < 220 && o0_left[0] < 220,
        "non-uniform outer glow (offset=0) must paint visible green outside left, got {o0_left:?}"
    );
    assert!(
        o0_right[1] > 200 && o0_right[2] < 220 && o0_right[0] < 220,
        "non-uniform outer glow (offset=0) must paint visible green outside right, got {o0_right:?}"
    );
    assert_eq!(
        px.at((o0.x + 20.0) as u32, (o0.y + 20.0) as u32),
        bgra([255, 255, 255, 255]),
        "non-uniform outer glow must be hollowed out inside transparent border box (center)"
    );
    assert_eq!(
        px.at((o0.x + 5.0) as u32, (o0.y + 20.0) as u32),
        bgra([255, 255, 255, 255]),
        "non-uniform outer glow must be hollowed out inside transparent border box (near edge)"
    );

    // 2. Non-uniform blurred outer shadow with offset: strong unmutilated glow right, exact white inside!
    let oo = sc
        .node(snap.find_label("NonUniformOuterOffset").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((oo.x + 20.0) as u32, (oo.y + 20.0) as u32),
        bgra([255, 255, 255, 255]),
        "non-uniform offset outer shadow must not bleed inside transparent box"
    );
    let oo_right = px.at((oo.right() + 2.0) as u32, (oo.y + 20.0) as u32);
    assert!(
        oo_right[1] > 220 && oo_right[2] < 120 && oo_right[0] < 120,
        "non-uniform offset outer shadow must blur full unclipped source (strong green at right+2), got {oo_right:?}"
    );

    // 3. Non-uniform blurred inset shadow (offset=0 & offset=10,10): visible blue inside, ZERO outward bleed!
    let i0 = sc
        .node(snap.find_label("NonUniformInsetZero").unwrap().id())
        .unwrap()
        .rect();
    let i0_edge = px.at((i0.x + 2.0) as u32, (i0.y + 30.0) as u32);
    let i0_mid = px.at((i0.x + 30.0) as u32, (i0.y + 30.0) as u32);
    assert!(
        i0_edge[0] > 200 && i0_edge[2] < 220 && i0_edge[1] < 220,
        "non-uniform inset shadow (offset=0) must paint visible blue near inner edge, got {i0_edge:?}"
    );
    assert!(
        i0_mid[2] > i0_edge[2] + 30,
        "non-uniform inset shadow must fade toward box center: edge={i0_edge:?}, mid={i0_mid:?}"
    );
    assert_eq!(
        px.at((i0.x - 3.0) as u32, (i0.y + 30.0) as u32),
        bgra([255, 255, 255, 255]),
        "non-uniform inset shadow (offset=0) must not bleed outside left"
    );
    assert_eq!(
        px.at((i0.right() + 3.0) as u32, (i0.y + 30.0) as u32),
        bgra([255, 255, 255, 255]),
        "non-uniform inset shadow (offset=0) must not bleed outside right"
    );

    let io = sc
        .node(snap.find_label("NonUniformInsetOffset").unwrap().id())
        .unwrap()
        .rect();
    let io_in = px.at((io.x + 5.0) as u32, (io.y + 30.0) as u32);
    assert!(
        io_in[0] > 200 && io_in[2] < 120,
        "non-uniform offset inset shadow must paint strong blue along left inner edge, got {io_in:?}"
    );
    assert_eq!(
        px.at((io.x - 3.0) as u32, (io.y + 30.0) as u32),
        bgra([255, 255, 255, 255]),
        "non-uniform offset inset shadow must not bleed outside box"
    );

    // 4. Blurred text-shadow & box-shadow under `overflow: hidden` (`item.clip` + `self_overflow_clip`): ZERO bleed!
    let clip_parent = sc
        .node(snap.find_label("OverflowClipParent").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at(
            (clip_parent.right() + 4.0) as u32,
            (clip_parent.y + 20.0) as u32
        ),
        bgra([255, 255, 255, 255]),
        "blurred text-shadow and box-shadow inside overflow:hidden parent must not bleed past item.clip"
    );
    let mut found_clipped_red = false;
    let mut found_clipped_green = false;
    for y in (clip_parent.y as u32)..(clip_parent.bottom() as u32) {
        for x in (clip_parent.x as u32)..(clip_parent.right() as u32) {
            let p = px.at(x, y);
            if p[2] > 220 && p[1] < 210 && p[0] < 210 {
                found_clipped_red = true;
            }
            if p[1] > 220 && p[2] < 210 && p[0] < 210 {
                found_clipped_green = true;
            }
        }
    }
    assert!(
        found_clipped_red && found_clipped_green,
        "clipped overflow:hidden parent must still paint blurred text-shadow (red={found_clipped_red}) and box-shadow (green={found_clipped_green}) inside clip"
    );

    let self_ov = sc
        .node(snap.find_label("SelfOverflowTextShadow").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at((self_ov.right() + 4.0) as u32, (self_ov.y + 14.0) as u32),
        bgra([255, 255, 255, 255]),
        "blurred text-shadow on overflow:hidden text must not bleed past self_overflow_clip"
    );

    // 5. Lossless wide-gamut polar `in oklch longer hue` vs sRGB stops.
    let p3_ol = sc
        .node(snap.find_label("P3OklchLonger").unwrap().id())
        .unwrap()
        .rect();
    let srgb_ol = sc
        .node(snap.find_label("SrgbOklchLonger").unwrap().id())
        .unwrap()
        .rect();
    let p_p3_ol = px.at((p3_ol.x + 40.0) as u32, (p3_ol.y + 10.0) as u32);
    let p_srgb_ol = px.at((srgb_ol.x + 40.0) as u32, (srgb_ol.y + 10.0) as u32);
    assert!(
        p_p3_ol[0] > p_p3_ol[1],
        "oklch longer hue red->green midpoint must pass through blue/purple longer arc, got {p_p3_ol:?}"
    );
    assert_ne!(
        p_p3_ol, p_srgb_ol,
        "DisplayP3 oklch longer hue must preserve lossless wide-gamut stops vs sRGB stops: p3={p_p3_ol:?} srgb={p_srgb_ol:?}"
    );

    // 6. Subpixel radial `in hsl increasing hue`: symmetric yellow-green on BOTH halves (zero rainbow strobe!).
    let rad_inc = sc
        .node(snap.find_label("SubpixelRadialInc").unwrap().id())
        .unwrap()
        .rect();
    let ri_left = px.at((rad_inc.x + 25.0) as u32, (rad_inc.y + 10.0) as u32);
    // Pixel center 25.5 mirrors across center 50.0 to pixel center 74.5 (index 74).
    let ri_right = px.at((rad_inc.x + 74.0) as u32, (rad_inc.y + 10.0) as u32);
    assert!(
        ri_left[2] > 120 && ri_left[1] > 120 && ri_left[0] < 30,
        "subpixel radial increasing-hue left half must stay smooth yellow-green (no rainbow strobe), got {ri_left:?}"
    );
    for ch in 0..4 {
        assert!(
            ri_left[ch].abs_diff(ri_right[ch]) <= 4,
            "subpixel radial increasing-hue must be symmetric left={ri_left:?} vs right={ri_right:?}"
        );
    }

    // 7. Subpixel radial 25% hard stop colliding with k/32 grid: crisp edge (zero 3px smear!).
    let rad_hs = sc
        .node(snap.find_label("SubpixelRadial25Hard").unwrap().id())
        .unwrap()
        .rect();
    let rh_in = px.at((rad_hs.x + 61.0) as u32, (rad_hs.y + 10.0) as u32);
    let rh_out = px.at((rad_hs.x + 64.0) as u32, (rad_hs.y + 10.0) as u32);
    assert!(
        rh_in[2] > 240 && rh_in[0] < 15,
        "subpixel radial 25% hard stop inside at x=61 must be pure red, got {rh_in:?}"
    );
    assert!(
        rh_out[0] > 240 && rh_out[2] < 15,
        "subpixel radial 25% hard stop outside at x=64 must be pure blue (no 3px smear), got {rh_out:?}"
    );

    // 8. Off-tile radial & off-tile conic repeating projections: distinct red AND blue stripes (no false Nyquist collapse!).
    for label in ["OffTileRadialRep", "OffTileConicRep"] {
        let r = sc
            .node(snap.find_label(label).unwrap().id())
            .unwrap()
            .rect();
        let mut saw_red = false;
        let mut saw_blue = false;
        for dx in 2..98 {
            let p = px.at((r.x + dx as f32) as u32, (r.y + 10.0) as u32);
            if p[2] > 220 && p[0] < 35 {
                saw_red = true;
            }
            if p[0] > 220 && p[2] < 35 {
                saw_blue = true;
            }
        }
        assert!(
            saw_red && saw_blue,
            "{label} must preserve visible repeating stripes instead of false Nyquist solid collapse (red={saw_red}, blue={saw_blue})"
        );
    }

    // 9. Collinear horizontal & vertical subpixel conics: uniform rays (zero sawtooth!).
    let col_h = sc
        .node(snap.find_label("CollinearConicH").unwrap().id())
        .unwrap()
        .rect();
    let ch_ref = px.at((col_h.x + 60.0) as u32, (col_h.y + 10.0) as u32);
    for dx in [62, 65, 70, 75, 80, 90] {
        let p = px.at((col_h.x + dx as f32) as u32, (col_h.y + 10.0) as u32);
        for ch in 0..4 {
            assert!(
                p[ch].abs_diff(ch_ref[ch]) <= 2,
                "horizontal collinear conic right ray must be uniform (no sawtooth): ref={ch_ref:?}, at+{dx}={p:?}"
            );
        }
    }
    let col_v = sc
        .node(snap.find_label("CollinearConicV").unwrap().id())
        .unwrap()
        .rect();
    let cv_ref = px.at((col_v.x + 10.0) as u32, (col_v.y + 6.0) as u32);
    // Top ray sits on the 0deg/360deg seam between red (0deg+) and blue (360deg-) -> ~50/50 purple.
    assert!(
        (100..=155).contains(&cv_ref[2]) && (100..=155).contains(&cv_ref[0]) && cv_ref[1] < 20,
        "vertical collinear conic 0deg/360deg top ray must blend red+blue to ~50/50 purple, got {cv_ref:?}"
    );
    for dy in [10, 14, 18, 22, 26] {
        let p = px.at((col_v.x + 10.0) as u32, (col_v.y + dy as f32) as u32);
        for ch in 0..4 {
            assert!(
                p[ch].abs_diff(cv_ref[ch]) <= 2,
                "vertical collinear conic top ray must be uniform (no sawtooth): ref={cv_ref:?}, at+{dy}={p:?}"
            );
        }
    }

    // 10. 2D subpixel small-radius repeating radial averages true multi-period domain (~purple, NOT pure red!).
    let small_r = sc
        .node(snap.find_label("Subpixel2DRadialSmallR").unwrap().id())
        .unwrap()
        .rect();
    let p_sr = px.at((small_r.x + 20.0) as u32, (small_r.y + 12.0) as u32);
    assert!(
        p_sr[2] > 90 && p_sr[0] > 90 && p_sr[2].abs_diff(p_sr[0]) < 40,
        "2D subpixel repeating-radial with r=0.01px spans ~14 periods and must average balanced purple (not red), got {p_sr:?}"
    );

    // 11. Extreme color hint `1%`: hits ~50/50 purple at x = 2px (1% of 200px).
    let hint1 = sc
        .node(snap.find_label("ExtremeHint1Pct").unwrap().id())
        .unwrap()
        .rect();
    let p_h1 = px.at((hint1.x + 2.0) as u32, (hint1.y + 12.0) as u32);
    assert!(
        (100..=155).contains(&p_h1[2]) && (100..=155).contains(&p_h1[0]),
        "extreme 1% color hint at x=2px must be ~50/50 purple, got {p_h1:?}"
    );

    // 12. Thick single-side, asymmetric opposing, and CSS triangle borders (no midpoint clipping!).
    let thick_top = sc
        .node(snap.find_label("ThickTopBorder").unwrap().id())
        .unwrap()
        .rect();
    let p_tt_in = px.at((thick_top.x + 50.0) as u32, (thick_top.y + 25.0) as u32);
    let p_tt_out = px.at((thick_top.x + 50.0) as u32, (thick_top.y + 35.0) as u32);
    assert!(
        p_tt_in[2] > 240 && p_tt_in[0] < 15 && p_tt_in[1] < 15,
        "30px top border on 40px box must paint red at y=25 (not clipped at y=20), got {p_tt_in:?}"
    );
    assert_eq!(p_tt_out, bgra([255, 255, 255, 255]));

    let asym = sc
        .node(snap.find_label("AsymTopBottomBorder").unwrap().id())
        .unwrap()
        .rect();
    let p_as_top = px.at((asym.x + 50.0) as u32, (asym.y + 25.0) as u32);
    let p_as_bot = px.at((asym.x + 50.0) as u32, (asym.y + 35.0) as u32);
    assert!(
        p_as_top[2] > 240 && p_as_top[0] < 15,
        "30px top / 10px bottom border must be red at y=25, got {p_as_top:?}"
    );
    assert!(
        p_as_bot[0] > 240 && p_as_bot[2] < 15,
        "30px top / 10px bottom border must be blue at y=35, got {p_as_bot:?}"
    );

    let tri = sc
        .node(snap.find_label("CssTriangleBorder").unwrap().id())
        .unwrap()
        .rect();
    let p_tri_in = px.at((tri.x + 20.0) as u32, (tri.y + 8.0) as u32);
    let p_tri_out = px.at((tri.x + 4.0) as u32, (tri.y + 8.0) as u32);
    assert!(
        p_tri_in[2] > 240 && p_tri_in[0] < 15,
        "CSS border triangle must reach apex (red at +20,+8), got {p_tri_in:?}"
    );
    assert_eq!(
        p_tri_out,
        bgra([255, 255, 255, 255]),
        "outside CSS border triangle at +4,+8 must be transparent/white, got {p_tri_out:?}"
    );

    // 13. Wide `> 4096px` target after `GpuRenderer::resize` with `background-clip: text`:
    //     must succeed without `IntermediateTextureError::TooLarge` and paint gradient text across full width!
    if context.capabilities().max_texture_dimension_2d >= 5120 {
        #[component]
        fn WideTextClipShowcase() -> MountResult<MountPlan> {
            const WIDE_H_TEXT: &str = "HHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHHH";
            view! {
                <view style="width: 5120px; height: 120px; background-color: #ffffff; padding: 16px">
                    <text
                        aria:label="WideGradText"
                        style="width: 4800px; height: 60px; font-size: 32px; color: transparent; background-image: linear-gradient(90deg, #ff0000, #0000ff); background-clip: text; white-space: nowrap"
                    >{WIDE_H_TEXT}</text>
                </view>
            }
        }

        let mut wide_app = Runtime::new();
        wide_app
            .mount(|| view! { <WideTextClipShowcase /> })
            .expect("mount wide");
        let wide_snap = wide_app.presentation().expect("wide snap");
        let mut wide_cache = SceneCache::with_text_assets(assets).expect("wide cache");
        let wide_scene = Scene::build_cached(
            &wide_snap,
            Viewport::new(5120.0, 120.0, 1.0).expect("wide viewport"),
            &test_env(),
            &InteractionPaths::default(),
            &mut wide_cache,
        )
        .expect("wide scene");

        let init_cfg = RenderTargetConfig::new(format, 320, 120).expect("init cfg");
        let mut renderer = GpuRenderer::new(&context, init_cfg);
        let wide_cfg = RenderTargetConfig::new(format, 5120, 120).expect("wide cfg");
        renderer.resize(wide_cfg);

        let mut paint = PaintCache::new();
        let wide_px = render_records(
            &context,
            &mut renderer,
            &wide_scene,
            &mut paint,
            format,
            5120,
            120,
        )
        .0;
        let mut found_left_red = false;
        let mut found_right_blue = false;
        for y in 16..76_u32 {
            for x in 16..300_u32 {
                let p = wide_px.at(x, y);
                if p[2] > 180 && p[0] < 80 {
                    found_left_red = true;
                }
            }
            for x in 4200..4780_u32 {
                let p = wide_px.at(x, y);
                if p[0] > 180 && p[2] < 80 {
                    found_right_blue = true;
                }
            }
        }
        assert!(
            found_left_red && found_right_blue,
            "5120px background-clip: text must paint red glyphs near left ({found_left_red}) and blue glyphs near right ({found_right_blue})"
        );
    }
}

#[test]
fn s03_calc_zero_axis_radius_dashed_border_subpixel_projection_tile_cap_and_4k_shadow() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn ZeroAxisRadiusAndTileCapShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 740px; height: 320px; background-color: #ffffff; display: flex; flex-direction: column; gap: 14px; padding: 14px">
                <view style="display: flex; flex-direction: row; gap: 16px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="CalcZeroAxisWide"
                        style="width: 200px; height: 20px; background-color: #ff0000; border-radius: calc(20% - 10px)"
                    />
                    <view
                        aria:label="CalcZeroAxisTall"
                        style="width: 20px; height: 80px; background-color: #0000ff; border-radius: calc(20% - 10px)"
                    />
                    <view
                        aria:label="SingleTopDashedThin"
                        style="width: 100px; height: 24px; box-sizing: border-box; background-color: #ffffff; border-top: 20px dashed #ff0000; border-right: 0; border-bottom: 0; border-left: 0"
                    />
                    <view
                        aria:label="SingleTopDashedSquare"
                        style="width: 100px; height: 100px; box-sizing: border-box; background-color: #ffffff; border-top: 10px dashed #ff0000; border-right: 0; border-bottom: 0; border-left: 0"
                    />
                    <view
                        aria:label="CollinearConicVRep"
                        style="width: 20px; height: 60px; background-image: repeating-conic-gradient(#ff0000 0deg, #ff0000 50deg, #0000ff 50deg, #0000ff 100deg); background-size: 0.1px 60px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 12px; background-color: #ffffff">
                    <view
                        aria:label="Polar101Subpixel"
                        style="width: 100px; height: 20px; background-image: radial-gradient(circle 50px at center in oklch longer hue, oklch(0.65 0.2 0deg) 0%, oklch(0.65 0.2 180deg) 1%, oklch(0.65 0.2 0deg) 2%, oklch(0.65 0.2 180deg) 3%, oklch(0.65 0.2 0deg) 4%, oklch(0.65 0.2 180deg) 5%, oklch(0.65 0.2 0deg) 6%, oklch(0.65 0.2 180deg) 7%, oklch(0.65 0.2 0deg) 8%, oklch(0.65 0.2 180deg) 9%, oklch(0.65 0.2 0deg) 10%, oklch(0.65 0.2 180deg) 11%, oklch(0.65 0.2 0deg) 12%, oklch(0.65 0.2 180deg) 13%, oklch(0.65 0.2 0deg) 14%, oklch(0.65 0.2 180deg) 15%, oklch(0.65 0.2 0deg) 16%, oklch(0.65 0.2 180deg) 17%, oklch(0.65 0.2 0deg) 18%, oklch(0.65 0.2 180deg) 19%, oklch(0.65 0.2 0deg) 20%, oklch(0.65 0.2 180deg) 21%, oklch(0.65 0.2 0deg) 22%, oklch(0.65 0.2 180deg) 23%, oklch(0.65 0.2 0deg) 24%, oklch(0.65 0.2 180deg) 25%, oklch(0.65 0.2 0deg) 26%, oklch(0.65 0.2 180deg) 27%, oklch(0.65 0.2 0deg) 28%, oklch(0.65 0.2 180deg) 29%, oklch(0.65 0.2 0deg) 30%, oklch(0.65 0.2 180deg) 31%, oklch(0.65 0.2 0deg) 32%, oklch(0.65 0.2 180deg) 33%, oklch(0.65 0.2 0deg) 34%, oklch(0.65 0.2 180deg) 35%, oklch(0.65 0.2 0deg) 36%, oklch(0.65 0.2 180deg) 37%, oklch(0.65 0.2 0deg) 38%, oklch(0.65 0.2 180deg) 39%, oklch(0.65 0.2 0deg) 40%, oklch(0.65 0.2 180deg) 41%, oklch(0.65 0.2 0deg) 42%, oklch(0.65 0.2 180deg) 43%, oklch(0.65 0.2 0deg) 44%, oklch(0.65 0.2 180deg) 45%, oklch(0.65 0.2 0deg) 46%, oklch(0.65 0.2 180deg) 47%, oklch(0.65 0.2 0deg) 48%, oklch(0.65 0.2 180deg) 49%, oklch(0.65 0.2 0deg) 50%, oklch(0.65 0.2 180deg) 51%, oklch(0.65 0.2 0deg) 52%, oklch(0.65 0.2 180deg) 53%, oklch(0.65 0.2 0deg) 54%, oklch(0.65 0.2 180deg) 55%, oklch(0.65 0.2 0deg) 56%, oklch(0.65 0.2 180deg) 57%, oklch(0.65 0.2 0deg) 58%, oklch(0.65 0.2 180deg) 59%, oklch(0.65 0.2 0deg) 60%, oklch(0.65 0.2 180deg) 61%, oklch(0.65 0.2 0deg) 62%, oklch(0.65 0.2 180deg) 63%, oklch(0.65 0.2 0deg) 64%, oklch(0.65 0.2 180deg) 65%, oklch(0.65 0.2 0deg) 66%, oklch(0.65 0.2 180deg) 67%, oklch(0.65 0.2 0deg) 68%, oklch(0.65 0.2 180deg) 69%, oklch(0.65 0.2 0deg) 70%, oklch(0.65 0.2 180deg) 71%, oklch(0.65 0.2 0deg) 72%, oklch(0.65 0.2 180deg) 73%, oklch(0.65 0.2 0deg) 74%, oklch(0.65 0.2 180deg) 75%, oklch(0.65 0.2 0deg) 76%, oklch(0.65 0.2 180deg) 77%, oklch(0.65 0.2 0deg) 78%, oklch(0.65 0.2 180deg) 79%, oklch(0.65 0.2 0deg) 80%, oklch(0.65 0.2 180deg) 81%, oklch(0.65 0.2 0deg) 82%, oklch(0.65 0.2 180deg) 83%, oklch(0.65 0.2 0deg) 84%, oklch(0.65 0.2 180deg) 85%, oklch(0.65 0.2 0deg) 86%, oklch(0.65 0.2 180deg) 87%, oklch(0.65 0.2 0deg) 88%, oklch(0.65 0.2 180deg) 89%, oklch(0.65 0.2 0deg) 90%, oklch(0.65 0.2 180deg) 91%, oklch(0.65 0.2 0deg) 92%, oklch(0.65 0.2 180deg) 93%, oklch(0.65 0.2 0deg) 94%, oklch(0.65 0.2 180deg) 95%, oklch(0.65 0.2 0deg) 96%, oklch(0.65 0.2 180deg) 97%, oklch(0.65 0.2 0deg) 98%, oklch(0.65 0.2 180deg) 99%, oklch(0.65 0.2 0deg) 100%); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="RepOklch20Subpixel"
                        style="width: 100px; height: 20px; background-image: repeating-radial-gradient(circle 2.5px in oklch, #ff0000, #0000ff); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="Narrow16BandsSubpixel"
                        style="width: 60px; height: 20px; background-image: linear-gradient(90deg, #0000ff 0%, #0000ff 2.625%, #ff0000 2.625%, #ff0000 3.625%, #0000ff 3.625%, #0000ff 8.875%, #ff0000 8.875%, #ff0000 9.875%, #0000ff 9.875%, #0000ff 15.125%, #ff0000 15.125%, #ff0000 16.125%, #0000ff 16.125%, #0000ff 21.375%, #ff0000 21.375%, #ff0000 22.375%, #0000ff 22.375%, #0000ff 27.625%, #ff0000 27.625%, #ff0000 28.625%, #0000ff 28.625%, #0000ff 33.875%, #ff0000 33.875%, #ff0000 34.875%, #0000ff 34.875%, #0000ff 40.125%, #ff0000 40.125%, #ff0000 41.125%, #0000ff 41.125%, #0000ff 46.375%, #ff0000 46.375%, #ff0000 47.375%, #0000ff 47.375%, #0000ff 52.625%, #ff0000 52.625%, #ff0000 53.625%, #0000ff 53.625%, #0000ff 58.875%, #ff0000 58.875%, #ff0000 59.875%, #0000ff 59.875%, #0000ff 65.125%, #ff0000 65.125%, #ff0000 66.125%, #0000ff 66.125%, #0000ff 71.375%, #ff0000 71.375%, #ff0000 72.375%, #0000ff 72.375%, #0000ff 77.625%, #ff0000 77.625%, #ff0000 78.625%, #0000ff 78.625%, #0000ff 83.875%, #ff0000 83.875%, #ff0000 84.875%, #0000ff 84.875%, #0000ff 90.125%, #ff0000 90.125%, #ff0000 91.125%, #0000ff 91.125%, #0000ff 96.375%, #ff0000 96.375%, #ff0000 97.375%, #0000ff 97.375%, #0000ff 100%); background-size: 0.2px 0.2px; background-repeat: repeat"
                    />
                </view>
                <view
                    aria:label="Radial70Stripes"
                    style="width: 700px; height: 24px; background-image: repeating-radial-gradient(circle 10px at 0% 50%, #ff0000 0%, #ff0000 50%, #0000ff 50%, #0000ff 100%); background-size: 700px 0.1px; background-repeat: repeat"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <ZeroAxisRadiusAndTileCapShowcase /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(740.0, 320.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 740, 320);

    // 1. Uniform calc(20% - 10px) zero-axis radius renders sharp corners (no beveled parallelogram).
    let wide_r = sc
        .node(snap.find_label("CalcZeroAxisWide").unwrap().id())
        .unwrap()
        .rect();
    for (dx, dy) in [(1.0_f32, 1.0_f32), (198.0, 1.0), (1.0, 18.0), (198.0, 18.0)] {
        let p = px.at((wide_r.x + dx) as u32, (wide_r.y + dy) as u32);
        assert!(
            p[2] > 240 && p[0] < 15 && p[1] < 15,
            "CalcZeroAxisWide sharp corner at ({dx},{dy}) must be pure red, got {p:?}"
        );
    }
    let tall_r = sc
        .node(snap.find_label("CalcZeroAxisTall").unwrap().id())
        .unwrap()
        .rect();
    for (dx, dy) in [(1.0_f32, 1.0_f32), (18.0, 1.0), (1.0, 78.0), (18.0, 78.0)] {
        let p = px.at((tall_r.x + dx) as u32, (tall_r.y + dy) as u32);
        assert!(
            p[0] > 240 && p[2] < 15 && p[1] < 15,
            "CalcZeroAxisTall sharp corner at ({dx},{dy}) must be pure blue, got {p:?}"
        );
    }

    // 2. Single-side dashed top borders have pure white dash gaps (zero non-active edge bleed).
    let thin_dash = sc
        .node(snap.find_label("SingleTopDashedThin").unwrap().id())
        .unwrap()
        .rect();
    let td_ink = px.at((thin_dash.x + 20.0) as u32, (thin_dash.y + 10.0) as u32);
    let td_gap = px.at((thin_dash.x + 80.0) as u32, (thin_dash.y + 10.0) as u32);
    assert!(
        td_ink[2] > 240 && td_ink[0] < 15 && td_ink[1] < 15,
        "100x24 top dashed border dash ink at x=20 must be red, got {td_ink:?}"
    );
    assert_eq!(
        td_gap,
        bgra([255, 255, 255, 255]),
        "100x24 top dashed border dash gap at x=80 must stay pure white (no bottom/right stroke bleed), got {td_gap:?}"
    );

    let sq_dash = sc
        .node(snap.find_label("SingleTopDashedSquare").unwrap().id())
        .unwrap()
        .rect();
    let sd_gap_mid = px.at((sq_dash.x + 40.0) as u32, (sq_dash.y + 5.0) as u32);
    let sd_gap_right = px.at((sq_dash.x + 97.0) as u32, (sq_dash.y + 5.0) as u32);
    assert_eq!(
        sd_gap_mid,
        bgra([255, 255, 255, 255]),
        "100x100 top dashed border gap at x=40 must stay white, got {sd_gap_mid:?}"
    );
    assert_eq!(
        sd_gap_right,
        bgra([255, 255, 255, 255]),
        "100x100 top dashed border trailing gap at x=97 must stay white (no right-edge bleed), got {sd_gap_right:?}"
    );

    // 3. Non-divisor repeating collinear vertical conic top ray wraps 360deg^- -> ~50/50 purple.
    let col_v_rep = sc
        .node(snap.find_label("CollinearConicVRep").unwrap().id())
        .unwrap()
        .rect();
    let p_cvr = px.at((col_v_rep.x + 10.0) as u32, (col_v_rep.y + 10.0) as u32);
    assert!(
        (100..=155).contains(&p_cvr[2]) && (100..=155).contains(&p_cvr[0]) && p_cvr[1] < 20,
        "non-divisor repeating collinear conic top ray must wrap seam to ~50/50 purple, got {p_cvr:?}"
    );

    // 4. 101-stop oklch longer hue radial AND 20-period oklch repeating radial cover tail x=90 (not white/black).
    for label in ["Polar101Subpixel", "RepOklch20Subpixel"] {
        let r = sc
            .node(snap.find_label(label).unwrap().id())
            .unwrap()
            .rect();
        let tail = px.at((r.x + 90.0) as u32, (r.y + 10.0) as u32);
        assert_ne!(
            tail,
            bgra([255, 255, 255, 255]),
            "{label} tail at x=90 must not truncate to transparent white, got {tail:?}"
        );
        assert!(
            tail[0] > 20 || tail[1] > 20 || tail[2] > 20,
            "{label} tail at x=90 must not truncate to black, got {tail:?}"
        );
    }

    // 5. 16 narrow 1% red bands centered at (i + 0.5)/16 average ~16% red / ~84% blue (NOT aliased 100% red).
    let narrow_r = sc
        .node(snap.find_label("Narrow16BandsSubpixel").unwrap().id())
        .unwrap()
        .rect();
    let p_nb = px.at((narrow_r.x + 30.0) as u32, (narrow_r.y + 10.0) as u32);
    assert!(
        p_nb[0] > 180 && p_nb[2] < 70,
        "16x1% red bands in blue must average ~16% red / ~84% blue (dominant blue), got {p_nb:?}"
    );

    // 6. 70-period 10px repeating radial on 700px wide view preserves crisp red & blue stripes past x=640.
    let s70 = sc
        .node(snap.find_label("Radial70Stripes").unwrap().id())
        .unwrap()
        .rect();
    let mut tail_red = false;
    let mut tail_blue = false;
    for dx in 650..695 {
        let p = px.at((s70.x + dx as f32) as u32, (s70.y + 12.0) as u32);
        if p[2] > 220 && p[0] < 35 {
            tail_red = true;
        }
        if p[0] > 220 && p[2] < 35 {
            tail_blue = true;
        }
    }
    assert!(
        tail_red && tail_blue,
        "70-period 10px repeating radial must stay crisply striped past x=650 (red={tail_red}, blue={tail_blue})"
    );

    // 7. Wide 5000px target: repeat-tile cap fallback paints x=4500 (zero blank tail past x=4096)
    //    AND 4096px full-width non-uniform blurred box-shadow keeps blur headroom without vanishing.
    if context.capabilities().max_texture_dimension_2d >= 5120 {
        #[component]
        fn WideTileCapAnd4kShadow() -> MountResult<MountPlan> {
            view! {
                <view style="width: 5000px; height: 96px; background-color: #ffffff; display: flex; flex-direction: column; gap: 16px">
                    <view
                        aria:label="WideRadialTileCap"
                        style="width: 5000px; height: 20px; background-image: radial-gradient(circle, #ff0000, #0000ff); background-size: 1px 20px; background-repeat: repeat-x"
                    />
                    <view
                        aria:label="FullWidth5kBlurredShadow"
                        style="width: 5000px; height: 24px; background-color: #ffffff; border-top-left-radius: 6px; box-shadow: 0 6px 12px #00ff00"
                    />
                </view>
            }
        }

        let mut wide_app = Runtime::new();
        wide_app
            .mount(|| view! { <WideTileCapAnd4kShadow /> })
            .expect("mount wide r6");
        let wide_snap = wide_app.presentation().expect("wide r6 snap");
        let mut wide_cache = SceneCache::new();
        let wide_scene = Scene::build_cached(
            &wide_snap,
            Viewport::new(5000.0, 96.0, 1.0).expect("wide r6 viewport"),
            &test_env(),
            &InteractionPaths::default(),
            &mut wide_cache,
        )
        .expect("wide r6 scene");

        let px_wide = render(&context, &wide_scene, format, 5000, 96);

        let cap_r = wide_scene
            .node(wide_snap.find_label("WideRadialTileCap").unwrap().id())
            .unwrap()
            .rect();
        let cap_head = px_wide.at((cap_r.x + 100.0) as u32, (cap_r.y + 10.0) as u32);
        let cap_tail = px_wide.at((cap_r.x + 4500.0) as u32, (cap_r.y + 10.0) as u32);
        assert_ne!(
            cap_head,
            bgra([255, 255, 255, 255]),
            "WideRadialTileCap head at x=100 must be painted, got {cap_head:?}"
        );
        assert_ne!(
            cap_tail,
            bgra([255, 255, 255, 255]),
            "WideRadialTileCap tail at x=4500 must be painted (not blank past 4096 tile cap), got {cap_tail:?}"
        );

        let sh_r = wide_scene
            .node(
                wide_snap
                    .find_label("FullWidth5kBlurredShadow")
                    .unwrap()
                    .id(),
            )
            .unwrap()
            .rect();
        // At bottom + 8px (2px beyond sharp offset=6px), a truly blurred sigma=6 shadow paints soft green.
        let sh_below = px_wide.at((sh_r.x + 2500.0) as u32, (sh_r.bottom() + 8.0) as u32);
        assert!(
            sh_below[1] > 200 && sh_below[2] < 235 && sh_below[0] < 235,
            "FullWidth5kBlurredShadow (5000px full width matching 5000px target) must keep filter headroom and paint blurred green glow past offset=6px, got {sh_below:?}"
        );
    }
}

#[test]
fn s03_dashed_border_corner_outline_dos_tiny_period_diagonal_bands_and_near_conic() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn TinyPeriodAndCornerOutlineShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 480px; height: 280px; background-color: #ffffff; display: flex; flex-direction: column; gap: 16px; padding: 16px">
                <view style="display: flex; flex-direction: row; gap: 20px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="ThickRoundedTopDashed"
                        style="width: 100px; height: 100px; box-sizing: border-box; background-color: #ffffff; border-top: 30px dashed #ff0000; border-right: 0; border-bottom: 0; border-left: 0; border-radius: 20px"
                    />
                    <view style="display: flex; flex-direction: column; gap: 14px; background-color: #ffffff">
                        <view
                            aria:label="CollapsedDashedOutline"
                            style="width: 100px; height: 4px; background-color: #ffffff; outline: 4px dashed #ff0000; outline-offset: -4px"
                        />
                        <view
                            aria:label="TinyRepeatingPeriodLinear"
                            style="width: 100px; height: 20px; background-image: repeating-linear-gradient(90deg, #ff0000 0px, #0000ff 0.0167px); background-size: 65535px 20px; background-repeat: repeat"
                        />
                        <view
                            aria:label="Diag45Narrow16Bands"
                            style="width: 60px; height: 20px; background-image: linear-gradient(45deg, #0000ff 0%, #0000ff 2.625%, #ff0000 2.625%, #ff0000 3.625%, #0000ff 3.625%, #0000ff 8.875%, #ff0000 8.875%, #ff0000 9.875%, #0000ff 9.875%, #0000ff 15.125%, #ff0000 15.125%, #ff0000 16.125%, #0000ff 16.125%, #0000ff 21.375%, #ff0000 21.375%, #ff0000 22.375%, #0000ff 22.375%, #0000ff 27.625%, #ff0000 27.625%, #ff0000 28.625%, #0000ff 28.625%, #0000ff 33.875%, #ff0000 33.875%, #ff0000 34.875%, #0000ff 34.875%, #0000ff 40.125%, #ff0000 40.125%, #ff0000 41.125%, #0000ff 41.125%, #0000ff 46.375%, #ff0000 46.375%, #ff0000 47.375%, #0000ff 47.375%, #0000ff 52.625%, #ff0000 52.625%, #ff0000 53.625%, #0000ff 53.625%, #0000ff 58.875%, #ff0000 58.875%, #ff0000 59.875%, #0000ff 59.875%, #0000ff 65.125%, #ff0000 65.125%, #ff0000 66.125%, #0000ff 66.125%, #0000ff 71.375%, #ff0000 71.375%, #ff0000 72.375%, #0000ff 72.375%, #0000ff 77.625%, #ff0000 77.625%, #ff0000 78.625%, #0000ff 78.625%, #0000ff 83.875%, #ff0000 83.875%, #ff0000 84.875%, #0000ff 84.875%, #0000ff 90.125%, #ff0000 90.125%, #ff0000 91.125%, #0000ff 91.125%, #0000ff 96.375%, #ff0000 96.375%, #ff0000 97.375%, #0000ff 97.375%, #0000ff 100%); background-size: 0.2px 0.2px; background-repeat: repeat"
                        />
                    </view>
                    <view style="display: flex; flex-direction: column; gap: 14px; background-color: #ffffff">
                        <view
                            aria:label="NearCenterConic"
                            style="width: 100px; height: 20px; background-image: conic-gradient(at 50% 0%, #ff0000, #0000ff); background-size: 100px 0.1px; background-repeat: repeat"
                        />
                        <view
                            aria:label="Radial5kTile9px"
                            style="width: 160px; height: 20px; background-image: repeating-radial-gradient(circle 9px at 0% 50%, #ff0000 0%, #ff0000 50%, #0000ff 50%, #0000ff 100%); background-size: 5000px 0.1px; background-repeat: repeat"
                        />
                    </view>
                </view>
                <view
                    aria:label="Huge33mDashedBorder"
                    style="width: 33554432px; height: 24px; box-sizing: border-box; background-color: #ffffff; border-top: 2px dashed #ff0000; border-right: 0; border-bottom: 0; border-left: 0"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <TinyPeriodAndCornerOutlineShowcase /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(480.0, 280.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 480, 280);

    // 1. Thick rounded per-side dashed border (`w=30, r=20`): NO unpainted triangular notch at (3, 25).
    let trd = sc
        .node(snap.find_label("ThickRoundedTopDashed").unwrap().id())
        .unwrap()
        .rect();
    let notch_pt = px.at((trd.x + 3.0) as u32, (trd.y + 25.0) as u32);
    assert!(
        notch_pt[2] > 240 && notch_pt[0] < 15 && notch_pt[1] < 15,
        "thick rounded dashed top border must fill corner wall at (3,25) solidly red (no notch), got {notch_pt:?}"
    );
    let corner_outside = px.at((trd.x + 2.0) as u32, (trd.y + 2.0) as u32);
    assert_eq!(
        corner_outside,
        bgra([255, 255, 255, 255]),
        "outer 20px border-radius corner must remain clipped white at (2,2), got {corner_outside:?}"
    );

    // 2. Collapsed uniform dashed outline (`100x4`, `outline: 4px dashed`, `offset: -4px`): visible red dashes & white gaps.
    let cdo = sc
        .node(snap.find_label("CollapsedDashedOutline").unwrap().id())
        .unwrap()
        .rect();
    let cdo_ink = px.at((cdo.x + 4.0) as u32, (cdo.y + 2.0) as u32);
    let cdo_gap = px.at((cdo.x + 16.0) as u32, (cdo.y + 2.0) as u32);
    assert!(
        cdo_ink[2] > 240 && cdo_ink[0] < 15 && cdo_ink[1] < 15,
        "collapsed dashed outline must paint visible red dash ink, got {cdo_ink:?}"
    );
    assert_eq!(
        cdo_gap,
        bgra([255, 255, 255, 255]),
        "collapsed dashed outline must preserve white dash gap, got {cdo_gap:?}"
    );

    // 3. Tiny positive repeating period (0.0167px on 65535px tile) averages ~50/50 purple (not last-stop blue).
    let tiny_r = sc
        .node(snap.find_label("TinyRepeatingPeriodLinear").unwrap().id())
        .unwrap()
        .rect();
    let p_tiny = px.at((tiny_r.x + 50.0) as u32, (tiny_r.y + 10.0) as u32);
    assert!(
        (100..=155).contains(&p_tiny[2]) && (100..=155).contains(&p_tiny[0]) && p_tiny[1] < 20,
        "tiny positive repeating linear period must average ~50/50 purple, got {p_tiny:?}"
    );

    // 4. Diagonal 45deg narrow 16x1% red bands average ~16% red / ~84% blue (NOT 0% red from 8x8 aliasing).
    let d45_r = sc
        .node(snap.find_label("Diag45Narrow16Bands").unwrap().id())
        .unwrap()
        .rect();
    let p_d45 = px.at((d45_r.x + 30.0) as u32, (d45_r.y + 10.0) as u32);
    assert!(
        (25..=60).contains(&p_d45[2]) && p_d45[0] > 190 && p_d45[1] < 15,
        "45deg diagonal 16x1% red bands must average ~16% red / ~84% blue, got {p_d45:?}"
    );

    // 5. Near-center non-collinear conic `at 50% 0%` preserves crisp atan2 transition at x=48 vs x=51.
    let nc_r = sc
        .node(snap.find_label("NearCenterConic").unwrap().id())
        .unwrap()
        .rect();
    let nc_left = px.at((nc_r.x + 48.0) as u32, (nc_r.y + 10.0) as u32);
    let nc_right = px.at((nc_r.x + 51.0) as u32, (nc_r.y + 10.0) as u32);
    assert!(
        nc_left[0] > 175 && nc_left[2] < 80,
        "near-center conic at x=48 must stay close to 75% blue (no 6px purple smear), got {nc_left:?}"
    );
    assert!(
        nc_right[2] > 175 && nc_right[0] < 80,
        "near-center conic at x=51 must stay close to 75% red (no 6px purple smear), got {nc_right:?}"
    );

    // 6. 5000px-wide tile with 9px repeating radial stays crisply striped (red & blue, not collapsed purple).
    let r5k = sc
        .node(snap.find_label("Radial5kTile9px").unwrap().id())
        .unwrap()
        .rect();
    let mut r5k_red = false;
    let mut r5k_blue = false;
    for dx in 2..155 {
        let p = px.at((r5k.x + dx as f32) as u32, (r5k.y + 10.0) as u32);
        if p[2] > 220 && p[0] < 35 {
            r5k_red = true;
        }
        if p[0] > 220 && p[2] < 35 {
            r5k_blue = true;
        }
    }
    assert!(
        r5k_red && r5k_blue,
        "5000px tile 9px repeating radial must preserve red & blue stripes (red={r5k_red}, blue={r5k_blue})"
    );

    // 7. Huge 33,554,432px dashed top border renders fast & bounded with crisp dashes and white gaps in viewport.
    let huge_r = sc
        .node(snap.find_label("Huge33mDashedBorder").unwrap().id())
        .unwrap()
        .rect();
    let mut saw_dash = false;
    let mut saw_gap = false;
    for dx in 0..40 {
        let p = px.at((huge_r.x + dx as f32) as u32, (huge_r.y + 1.0) as u32);
        if p[2] > 220 && p[0] < 35 {
            saw_dash = true;
        }
        if p == bgra([255, 255, 255, 255]) {
            saw_gap = true;
        }
    }
    assert!(
        saw_dash && saw_gap,
        "33,554,432px dashed border must render bounded crisp dashes & gaps in viewport (dash={saw_dash}, gap={saw_gap})"
    );
}

#[test]
fn s03_asymmetric_dashed_oversized_arc_huge_repeating_hidpi_polar_and_conic_wedge() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn AsymmetricDashAndConicWedgeShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 520px; height: 340px; background-color: #ffffff; display: flex; flex-direction: column; gap: 12px; padding: 12px">
                <view style="display: flex; flex-direction: row; gap: 16px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="AsymRoundedDashed"
                        style="width: 100px; height: 100px; box-sizing: border-box; background-color: #ffffff; border-top: 2px dashed #ff0000; border-left: 20px dashed #ff0000; border-right: 0; border-bottom: 0; border-radius: 50px"
                    />
                    <view style="display: flex; flex-direction: column; gap: 8px; background-color: #ffffff">
                        <view
                            aria:label="HugeLinear90"
                            style="width: 33554432px; height: 18px; background-image: repeating-linear-gradient(90deg, #ff0000 0px 10px, #0000ff 10px 20px)"
                        />
                        <view
                            aria:label="HugeLinear270"
                            style="width: 33554432px; height: 18px; background-image: repeating-linear-gradient(270deg, #ff0000 0px 10px, #0000ff 10px 20px)"
                        />
                        <view
                            aria:label="HugeEllipseRadial"
                            style="width: 160px; height: 24px; background-image: repeating-radial-gradient(ellipse 33554432px 16777216px at 0% 50%, #ff0000 0px 10px, #0000ff 10px 20px)"
                        />
                        <view
                            aria:label="ConicWedge25"
                            style="width: 40px; height: 20px; background-image: repeating-conic-gradient(from -22.5deg, #ff0000 0deg 45deg, #0000ff 45deg 90deg); background-size: 0.4px 0.4px; background-repeat: repeat"
                        />
                    </view>
                </view>
                <view
                    aria:label="PolarIncreasing800"
                    style="width: 240px; height: 20px; background-image: repeating-radial-gradient(in hsl increasing hue circle 1px at 0px -3px, #ff0900 0%, #ff0000 100%); background-size: 800px 0.1px; background-repeat: repeat"
                />
                <view
                    aria:label="OversizedEllipticalDotted"
                    style="width: 33554432px; height: 120px; box-sizing: border-box; background-color: #ffffff; border: 4px dotted #ff0000; border-top-left-radius: 16777216px 100px; transform: translateX(-16777000px)"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <AsymmetricDashAndConicWedgeShowcase /> })
        .expect("mount");
    let snap = app.presentation().expect("snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(520.0, 340.0, 1.0).expect("viewport"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 520, 340);

    // 1. Asymmetric rounded dashed border (2px top, 20px left, R=50): inner corner ring at x=42, y=3
    //    lies inside top miter sector (y <= 0.1*x = 4.2) and outside inner ellipse (30,48) -> must NOT leave
    //    an unpainted white sliver when a dash covers that region (test the full inner corner strip x=26..48).
    let asym = sc
        .node(snap.find_label("AsymRoundedDashed").unwrap().id())
        .unwrap()
        .rect();
    let mut saw_inner_corner_red = false;
    for dx in 28..=46 {
        // Compute exact inner ellipse y for center (50, 50), radii (30, 48): y_inner = 50 - 48*sqrt(1 - ((50-x)/30)^2).
        let x_rel = f64::from(dx);
        let u = (50.0 - x_rel) / 30.0;
        let y_inner = 50.0 - 48.0 * (1.0 - u * u).max(0.0).sqrt();
        let y_sample = (y_inner - 0.5).floor();
        if y_sample <= 0.1 * x_rel && y_sample >= 2.0 {
            let p = px.at(
                (asym.x + dx as f32) as u32,
                (asym.y + y_sample as f32) as u32,
            );
            if p[2] > 200 && p[0] < 60 && p[1] < 60 {
                saw_inner_corner_red = true;
            }
        }
    }
    assert!(
        saw_inner_corner_red,
        "asymmetric rounded dashed border (2px top / 20px left / R=50) must paint inner corner ring red (no unpainted sliver)"
    );

    // 2. Huge 33,554,432px repeating linear (90deg & 270deg) AND repeating ellipse radial (20px period):
    //    must render crisp alternating red AND blue stripes (no premature solid collapse or vello_common rejection!).
    for label in ["HugeLinear90", "HugeLinear270", "HugeEllipseRadial"] {
        let r = sc
            .node(snap.find_label(label).unwrap().id())
            .unwrap()
            .rect();
        let mut saw_red = false;
        let mut saw_blue = false;
        for dx in 2..120 {
            let p = px.at((r.x + dx as f32) as u32, (r.y + 9.0) as u32);
            if p[2] > 220 && p[0] < 35 && p[1] < 35 {
                saw_red = true;
            }
            if p[0] > 220 && p[2] < 35 && p[1] < 35 {
                saw_blue = true;
            }
        }
        assert!(
            saw_red && saw_blue,
            "{label} with 20px physical period must render crisp red & blue stripes (red={saw_red}, blue={saw_blue})"
        );
    }

    // 3. Repeating conic from -22.5deg span=0.25 on 0.4x0.4px square: exact wedge area weight gives
    //    ~41.42% red / ~58.58% blue -> blue channel must clearly exceed red channel on GPU!
    let cw = sc
        .node(snap.find_label("ConicWedge25").unwrap().id())
        .unwrap()
        .rect();
    let p_cw = px.at((cw.x + 20.0) as u32, (cw.y + 10.0) as u32);
    assert!(
        p_cw[0] > p_cw[2] + 30 && p_cw[1] < 15,
        "repeating conic wedge-weighted average must be ~58.6% blue / ~41.4% red (B > R + 30), got {p_cw:?}"
    );

    // 4. 800-period `in hsl increasing hue` subpixel radial must traverse green/cyan/blue forward
    //    (NOT starve the right half into backwards yellow-red, and must NOT match white background!).
    let pol = sc
        .node(snap.find_label("PolarIncreasing800").unwrap().id())
        .unwrap()
        .rect();
    let has_saturated_cyan_blue = |range: std::ops::Range<u32>| {
        range.into_iter().any(|dx| {
            let p = px.at((pol.x + dx as f32) as u32, (pol.y + 10.0) as u32);
            p[0] > 120 && p[1] > 80 && p[2] < 100
        })
    };
    assert!(
        has_saturated_cyan_blue(1..40) && has_saturated_cyan_blue(180..238),
        "800-period hsl increasing subpixel radial must preserve saturated non-white cyan/blue on both left and right halves"
    );

    // 5. Oversized elliptical dotted arc (33M px width, border-top-left-radius: 16777216px 100px,
    //    translated so the top of the 16.7M px elliptical arc crosses x_screen = 20..216 with full 4px ring thickness):
    //    clips cubic arc cleanly and renders crisp red dots & pure white gaps (NOT faded pink uniform ring!).
    let oed = sc
        .node(snap.find_label("OversizedEllipticalDotted").unwrap().id())
        .unwrap()
        .rect();
    let mut saw_dot_red = false;
    let mut saw_dot_gap = false;
    for sx in 20..180 {
        let p = px.at(sx, (oed.y + 2.0) as u32);
        if p[2] > 220 && p[0] < 40 && p[1] < 40 {
            saw_dot_red = true;
        }
        if p == bgra([255, 255, 255, 255]) {
            saw_dot_gap = true;
        }
    }
    assert!(
        saw_dot_red && saw_dot_gap,
        "oversized elliptical dotted arc must clip and draw crisp red dots & white gaps (dot={saw_dot_red}, gap={saw_dot_gap})"
    );

    // 6. High-DPI physical pixel scale (1.5x): 0.4px logical tile is 0.6 physical px (>= 0.5) ->
    //    must NOT collapse to uniform purple at scale=1.5, contrasting with scale=1.0!
    #[component]
    fn HiDpiTileShowcase() -> MountResult<MountPlan> {
        view! {
            <view
                aria:label="HiDpiTile"
                style="width: 60px; height: 20px; background-image: linear-gradient(90deg, #ff0000 0% 50%, #0000ff 50% 100%); background-size: 0.4px 20px; background-repeat: repeat-x"
            />
        }
    }
    let mut hi_app = Runtime::new();
    hi_app
        .mount(|| view! { <HiDpiTileShowcase /> })
        .expect("mount hidpi");
    let hi_snap = hi_app.presentation().expect("hidpi snap");

    let mut hi_cache = SceneCache::new();
    let sc_1x = Scene::build_cached(
        &hi_snap,
        Viewport::new(60.0, 20.0, 1.0).expect("vp 1x"),
        &test_env(),
        &InteractionPaths::default(),
        &mut hi_cache,
    )
    .expect("sc 1x");
    let px_1x = render(&context, &sc_1x, format, 60, 20);
    let mut hi_cache_15 = SceneCache::new();
    let sc_15x = Scene::build_cached(
        &hi_snap,
        Viewport::new(60.0, 20.0, 1.5).expect("vp 1.5x"),
        &test_env(),
        &InteractionPaths::default(),
        &mut hi_cache_15,
    )
    .expect("sc 1.5x");
    let px_15x = render(&context, &sc_15x, format, 90, 30);

    // At 1.0x (0.4 physical px < 0.5): uniform collapsed purple across x.
    let p1x_ref = px_1x.at(10, 10);
    assert!(
        (100..=155).contains(&p1x_ref[2]) && (100..=155).contains(&p1x_ref[0]),
        "1.0x 0.4px tile should collapse to uniform purple, got {p1x_ref:?}"
    );
    for x in 10..50 {
        assert_eq!(px_1x.at(x, 10), p1x_ref);
    }
    // At 1.5x (0.6 physical px >= 0.5): preserves non-collapsed repeating gradient with visible horizontal modulation!
    let mut min_r = 255u8;
    let mut max_r = 0u8;
    for x in 10..70 {
        let r = px_15x.at(x, 15)[2];
        min_r = min_r.min(r);
        max_r = max_r.max(r);
    }
    assert!(
        max_r.saturating_sub(min_r) >= 40,
        "1.5x 0.4px logical tile (0.6 physical px) must NOT collapse to uniform solid (min_r={min_r}, max_r={max_r})"
    );
}

#[test]
fn s03_composed_scales_lut_trailing_pad_minor_avg_unwrapping_and_closed_dash_phase() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn ComposedScalesAndDashPhaseShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 560px; height: 320px; background-color: #ffffff; display: flex; flex-direction: column; gap: 8px; padding: 8px">
                <view style="display: flex; flex-direction: row; gap: 10px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="Scale4MLinearClip"
                        style="width: 100px; height: 24px; overflow: hidden; background-color: #ffffff"
                    >
                        <view
                            style="width: 1px; height: 1px; transform: scale(2000) scale(2000); transform-origin: 0 0; background-image: repeating-linear-gradient(90deg, #ff0000 0%, #0000ff 0.0001%, #ff0000 0.0002%)"
                        />
                    </view>
                    <view
                        aria:label="AnisoConicClip"
                        style="width: 100px; height: 24px; overflow: hidden; background-color: #ffffff"
                    >
                        <view
                            style="width: 1px; height: 100px; transform: scale(100, 1); transform-origin: 0 0; background-image: repeating-conic-gradient(from 0deg at 50% 50%, #ff0000 0deg, #0000ff 0.2deg)"
                        />
                    </view>
                    <view
                        aria:label="FarTinyConicOpaque"
                        style="width: 40px; height: 24px; background-image: conic-gradient(at 33554432px 50%, #ff0000, #0000ff); background-size: 0.0001% 0.0001%; background-repeat: repeat"
                    />
                    <view
                        aria:label="ThinEllipseMinorAvg"
                        style="width: 100px; height: 24px; background-image: radial-gradient(ellipse 100px 0.1px at center, #ff0000 0%, #0000ff 100%); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                    <view
                        aria:label="ConicOuterStripes"
                        style="width: 100px; height: 24px; background-image: repeating-conic-gradient(from 0deg at 50% 0%, #ff0000 0deg, #0000ff 0.72deg); background-size: 100px 0.1px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 10px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="RadialTrailPad100"
                        style="width: 80px; height: 80px; background-image: radial-gradient(circle closest-side, #ff0000 0%, #ff0000 100%, #0000ff 100%)"
                    />
                    <view style="display: flex; flex-direction: column; gap: 6px; background-color: #ffffff">
                        <view
                            aria:label="ProjConicNoWrap"
                            style="width: 120px; height: 20px; background-image: repeating-conic-gradient(from 0deg at 0% 50.1%, #ff0000 0deg, #0000ff 90deg); background-size: 1000px 0.1px; background-repeat: repeat; background-position: -300px 0px"
                        />
                        <view
                            aria:label="HugePosRadialHard"
                            style="width: 120px; height: 20px; background-image: radial-gradient(circle 3px at -28193828px 50%, #ff0000 0px, #00ff00 28203328px, #0000ff 28203328px); background-size: 19000px 0.4px; background-repeat: repeat-y; background-position: -9440px 0px"
                        />
                        <view
                            aria:label="PolarTail560"
                            style="width: 120px; height: 20px; background-image: repeating-radial-gradient(in hsl increasing hue circle 1px at 0px -3px, #ff0900 0%, #ff0000 100%); background-size: 800px 0.1px; background-repeat: repeat; background-position: -560px 0px"
                        />
                    </view>
                </view>
                <view
                    aria:label="ClosedDashPhase33M"
                    style="width: 33554432px; height: 40px; box-sizing: border-box; background-color: #ffffff; border: 4px dashed #ff0000"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <ComposedScalesAndDashPhaseShowcase /> })
        .expect("mount composed scales");
    let snap = app.presentation().expect("composed scales snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(560.0, 320.0, 1.0).expect("vp composed scales"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc composed scales");
    let px = render(&context, &sc, format, 560, 320);

    // 1. Scale4MLinearClip: composed scale(4e6) on tiny logical repeating linear renders alternating 8px red/blue stripes.
    let s4m = sc
        .node(snap.find_label("Scale4MLinearClip").unwrap().id())
        .unwrap()
        .rect();
    let (mut saw_r, mut saw_b) = (false, false);
    for dx in 2..90 {
        let p = px.at((s4m.x + dx as f32) as u32, (s4m.y + 12.0) as u32);
        if p[2] > 200 && p[0] < 60 {
            saw_r = true;
        }
        if p[0] > 200 && p[2] < 60 {
            saw_b = true;
        }
    }
    assert!(
        saw_r && saw_b,
        "composed scale(2000) scale(2000) repeating linear must render crisp red/blue stripes (r={saw_r}, b={saw_b})"
    );

    // 2. AnisoConicClip: scale(100, 1) repeating conic (0.2deg) shows visible top-edge modulation.
    let ac = sc
        .node(snap.find_label("AnisoConicClip").unwrap().id())
        .unwrap()
        .rect();
    let (mut ac_min_r, mut ac_max_r) = (255u8, 0u8);
    for dx in 5..95 {
        let p = px.at((ac.x + dx as f32) as u32, (ac.y + 1.0) as u32);
        ac_min_r = ac_min_r.min(p[2]);
        ac_max_r = ac_max_r.max(p[2]);
    }
    assert!(
        ac_max_r.saturating_sub(ac_min_r) >= 40,
        "anisotropic scale(100,1) repeating conic must render alternating stripes (min_r={ac_min_r}, max_r={ac_max_r})"
    );

    // 3. FarTinyConicOpaque: far-center tiny conic tile renders opaque ~25% red / 75% blue (NOT white transparent).
    let ftc = sc
        .node(snap.find_label("FarTinyConicOpaque").unwrap().id())
        .unwrap()
        .rect();
    let p_ftc = px.at((ftc.x + 20.0) as u32, (ftc.y + 12.0) as u32);
    assert!(
        p_ftc[0] > 165 && p_ftc[1] < 20 && (35..=95).contains(&p_ftc[2]),
        "far-center tiny conic tile must be opaque ~25% red / 75% blue, got {p_ftc:?}"
    );

    // 4. ThinEllipseMinorAvg: center x=50 shows minor-axis averaged purple tint (B >= 45), NOT pure red.
    let te = sc
        .node(snap.find_label("ThinEllipseMinorAvg").unwrap().id())
        .unwrap()
        .rect();
    let p_te = px.at((te.x + 50.0) as u32, (te.y + 12.0) as u32);
    assert!(
        p_te[0] >= 45 && p_te[2] >= 150 && p_te[1] < 20,
        "thin ellipse center must show minor-axis averaged ~75/25 purple (B >= 45), got {p_te:?}"
    );

    // 5. ConicOuterStripes: repeating conic at 50% 0% preserves outer modulation (not flat solid average).
    let cos = sc
        .node(snap.find_label("ConicOuterStripes").unwrap().id())
        .unwrap()
        .rect();
    let (mut cos_min_r, mut cos_max_r) = (255u8, 0u8);
    for dx in 55..98 {
        let p = px.at((cos.x + dx as f32) as u32, (cos.y + 12.0) as u32);
        cos_min_r = cos_min_r.min(p[2]);
        cos_max_r = cos_max_r.max(p[2]);
    }
    assert!(
        cos_max_r.saturating_sub(cos_min_r) >= 25,
        "repeating conic at 50% 0% must preserve visible outer modulation (min_r={cos_min_r}, max_r={cos_max_r})"
    );

    // 6. RadialTrailPad100: interior is pure red AND all 4 exterior corners are pure blue (no LUT tail drop!).
    let rtp = sc
        .node(snap.find_label("RadialTrailPad100").unwrap().id())
        .unwrap()
        .rect();
    let p_center = px.at((rtp.x + 40.0) as u32, (rtp.y + 40.0) as u32);
    assert!(
        p_center[2] > 240 && p_center[0] < 15,
        "RadialTrailPad100 center must be red, got {p_center:?}"
    );
    for (cx, cy) in [(3.0, 3.0), (76.0, 3.0), (3.0, 76.0), (76.0, 76.0)] {
        let pc = px.at((rtp.x + cx) as u32, (rtp.y + cy) as u32);
        assert!(
            pc[0] > 240 && pc[2] < 15 && pc[1] < 15,
            "RadialTrailPad100 exterior corner ({cx},{cy}) must be pure blue, got {pc:?}"
        );
    }

    // 7. ProjConicNoWrap: u in [0.3, 0.42] renders pure blue across all pixels (zero false red sawtooth!).
    let proj_conic = sc
        .node(snap.find_label("ProjConicNoWrap").unwrap().id())
        .unwrap()
        .rect();
    for dx in (5..115).step_by(5) {
        let p = px.at(
            (proj_conic.x + dx as f32) as u32,
            (proj_conic.y + 10.0) as u32,
        );
        assert!(
            p[0] > 240 && p[2] < 15,
            "ProjConicNoWrap at dx={dx} must stay pure blue (zero false period wrap), got {p:?}"
        );
    }

    // 8. HugePosRadialHard: hard stop at u=0.5 (x=60px) splits pure lime (x=40) and pure blue (x=68, x=100).
    let hpr = sc
        .node(snap.find_label("HugePosRadialHard").unwrap().id())
        .unwrap()
        .rect();
    let p_lime = px.at((hpr.x + 40.0) as u32, (hpr.y + 10.0) as u32);
    let p_blue_near = px.at((hpr.x + 68.0) as u32, (hpr.y + 10.0) as u32);
    let p_blue_far = px.at((hpr.x + 100.0) as u32, (hpr.y + 10.0) as u32);
    assert!(
        p_lime[1] > 240 && p_lime[0] < 15,
        "HugePosRadialHard left of hard stop must be lime, got {p_lime:?}"
    );
    assert!(
        p_blue_near[0] > 240 && p_blue_near[1] < 15 && p_blue_far[0] > 240 && p_blue_far[1] < 15,
        "HugePosRadialHard right of hard stop must be pure blue, got near={p_blue_near:?} far={p_blue_far:?}"
    );

    // 9. PolarTail560: right tail [560..680] of 800-period hsl increasing radial shows saturated cyan/blue.
    let pt = sc
        .node(snap.find_label("PolarTail560").unwrap().id())
        .unwrap()
        .rect();
    let saw_tail_cyan = (2..118).any(|dx| {
        let p = px.at((pt.x + dx as f32) as u32, (pt.y + 10.0) as u32);
        p[0] > 120 && p[1] > 80 && p[2] < 100
    });
    assert!(
        saw_tail_cyan,
        "PolarTail560 right tail [560..680] must show saturated non-white cyan/blue"
    );

    // 10. ClosedDashPhase33M: Top edge starts with full 12px red dash (x=2..13), white gap (x=15..20),
    //     next red dash (x=23..33), and mitered TL corner (1, 1) red!
    let cdp = sc
        .node(snap.find_label("ClosedDashPhase33M").unwrap().id())
        .unwrap()
        .rect();
    let p_tl = px.at((cdp.x + 1.0) as u32, (cdp.y + 1.0) as u32);
    let p_d1 = px.at((cdp.x + 8.0) as u32, (cdp.y + 2.0) as u32);
    let p_gap = px.at((cdp.x + 18.0) as u32, (cdp.y + 2.0) as u32);
    let p_d2 = px.at((cdp.x + 28.0) as u32, (cdp.y + 2.0) as u32);
    assert!(
        p_tl[2] > 230 && p_tl[0] < 20,
        "ClosedDashPhase33M TL miter corner must be solid red, got {p_tl:?}"
    );
    assert!(
        p_d1[2] > 230 && p_d1[0] < 20,
        "ClosedDashPhase33M first Top dash at x=8 (phase=0) must be red, got {p_d1:?}"
    );
    assert_eq!(
        p_gap,
        bgra([255, 255, 255, 255]),
        "ClosedDashPhase33M Top gap at x=18 (phase=0) must be white (no 8px phase shift!), got {p_gap:?}"
    );
    assert!(
        p_d2[2] > 230 && p_d2[0] < 20,
        "ClosedDashPhase33M second Top dash at x=28 (phase=0) must be red, got {p_d2:?}"
    );
}

#[test]
fn s03_srgb_missing_offtile_lut_tiny_conic_border_join_collinear_and_anchored_repeat() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn SrgbMissingAndAnchoredRepeatShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 460px; height: 290px; display: flex; flex-direction: column; gap: 8px; padding: 8px; background-color: #ffffff">
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #ffffff">
                    <view
                        aria:label="SrgbMissingLin"
                        style="width: 80px; height: 24px; background-image: linear-gradient(90deg in srgb, rgb(255 0 0), color(srgb none 0 0))"
                    />
                    <view
                        aria:label="SrgbMissingRad"
                        style="width: 60px; height: 60px; background-image: radial-gradient(circle closest-side in srgb, #ff0000, color(srgb none 0 0) 100%)"
                    />
                    <view
                        aria:label="OffTileLin"
                        style="width: 80px; height: 24px; background-image: linear-gradient(to right, #ff0000 0%, #0000ff 100%, #ffff00 33554432px); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="OffTileConic"
                        style="width: 60px; height: 60px; background-image: conic-gradient(from 0deg, #ff0000 0deg, #0000ff 360deg, #ffff00 2000000deg)"
                    />
                    <view
                        aria:label="TinyConicCentered10M"
                        style="width: 80px; height: 60px; background-size: 10000000px 60px; background-image: repeating-conic-gradient(#ff0000 0.0011%, #0000ff 0.004deg)"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="SharpDash20"
                        style="width: 80px; height: 80px; box-sizing: border-box; background-color: #ffffff; border: 20px dashed #ff0000"
                    />
                    <view
                        aria:label="CollinearConic3px"
                        style="width: 150px; height: 24px; overflow: hidden; background-color: #ffffff"
                    >
                        <view
                            style="width: 33554432px; height: 1px; transform: scale(29); transform-origin: 0 0; background-image: conic-gradient(from 0deg at 3px 50%, #ff0000, #0000ff); background-size: 33554432px 0.0166667px; background-repeat: repeat-y"
                        />
                    </view>
                    <view
                        aria:label="AnchoredTileRep"
                        style="width: 80px; height: 24px; background-image: linear-gradient(to right, #ff0000 0%, #ff0000 50%, #0000ff 50%, #0000ff 100%); background-size: 4px 24px; background-position: -33554432px 0px; background-repeat: repeat"
                    />
                </view>
                <view
                    aria:label="DottedSeamAlpha33M"
                    style="width: 33554432px; height: 107px; box-sizing: border-box; background-color: #ffffff; border: 1px dotted rgba(255, 0, 0, 0.5)"
                />
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <SrgbMissingAndAnchoredRepeatShowcase /> })
        .expect("mount anchored repeat");
    let snap = app.presentation().expect("anchored repeat snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(460.0, 290.0, 1.0).expect("vp anchored repeat"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc anchored repeat");
    let px = render(&context, &sc, format, 460, 290);

    // 1. SrgbMissingLin & SrgbMissingRad: solid red across interior AND outer corners (no black zeroing).
    let sml = sc
        .node(snap.find_label("SrgbMissingLin").unwrap().id())
        .unwrap()
        .rect();
    for dx in [4.0, 40.0, 76.0] {
        let p = px.at((sml.x + dx) as u32, (sml.y + 12.0) as u32);
        assert!(
            p[2] > 245 && p[1] < 10 && p[0] < 10,
            "SrgbMissingLin at dx={dx} must stay solid red, got {p:?}"
        );
    }
    let smr = sc
        .node(snap.find_label("SrgbMissingRad").unwrap().id())
        .unwrap()
        .rect();
    for (dx, dy) in [(30.0, 30.0), (2.0, 2.0), (57.0, 57.0)] {
        let p = px.at((smr.x + dx) as u32, (smr.y + dy) as u32);
        assert!(
            p[2] > 245 && p[1] < 10 && p[0] < 10,
            "SrgbMissingRad at ({dx},{dy}) must stay solid red including exterior pad, got {p:?}"
        );
    }

    // 2. OffTileLin & OffTileConic: midpoint is ~50/50 purple (not solid blue from LUT crush).
    let otl = sc
        .node(snap.find_label("OffTileLin").unwrap().id())
        .unwrap()
        .rect();
    let p_otl_mid = px.at((otl.x + 40.0) as u32, (otl.y + 12.0) as u32);
    assert!(
        p_otl_mid[2] > 100 && p_otl_mid[0] > 100 && p_otl_mid[1] < 20,
        "OffTileLin midpoint must be ~50/50 purple, got {p_otl_mid:?}"
    );
    let otc = sc
        .node(snap.find_label("OffTileConic").unwrap().id())
        .unwrap()
        .rect();
    let p_otc_bot = px.at((otc.x + 30.0) as u32, (otc.y + 52.0) as u32);
    assert!(
        p_otc_bot[2] > 100 && p_otc_bot[0] > 100 && p_otc_bot[1] < 20,
        "OffTileConic 180deg midpoint must be ~50/50 purple, got {p_otc_bot:?}"
    );

    // 3. TinyConicCentered10M: visible edge renders alternating horizontal red/blue stripes.
    let tcc = sc
        .node(snap.find_label("TinyConicCentered10M").unwrap().id())
        .unwrap()
        .rect();
    let (mut max_r, mut max_b) = (0u8, 0u8);
    for dy in 2..58 {
        let p = px.at((tcc.x + 40.0) as u32, (tcc.y + dy as f32) as u32);
        max_r = max_r.max(p[2]);
        max_b = max_b.max(p[0]);
    }
    assert!(
        max_r > 200 && max_b > 200,
        "TinyConicCentered10M must render alternating red/blue stripes, got max_r={max_r} max_b={max_b}"
    );

    // 4a. SharpDash20 (80x80, mid_side=60, period=100): active dashes wrap TL & BR corners with Join::Miter!
    let sd20 = sc
        .node(snap.find_label("SharpDash20").unwrap().id())
        .unwrap()
        .rect();
    for (dx, dy) in [(1.0, 1.0), (78.0, 78.0)] {
        let p = px.at((sd20.x + dx) as u32, (sd20.y + dy) as u32);
        assert!(
            p[2] > 235 && p[1] < 20 && p[0] < 20,
            "SharpDash20 outer sharp corner ({dx},{dy}) must be solid red (Join::Miter), got {p:?}"
        );
    }

    // 4b. DottedSeamAlpha33M: TL corner dot matches single-pass Top interior dot alpha (no 0.75 double-alpha overdraw) & clean white interior.
    let dsa = sc
        .node(snap.find_label("DottedSeamAlpha33M").unwrap().id())
        .unwrap()
        .rect();
    let mut min_corner_g = 255u8;
    for dy in 0..3 {
        for dx in 0..3 {
            let p = px.at((dsa.x + dx as f32) as u32, (dsa.y + dy as f32) as u32);
            min_corner_g = min_corner_g.min(p[1]);
        }
    }
    let mut min_top_dot_g = 255u8;
    for dx in 4..16 {
        let p = px.at((dsa.x + dx as f32) as u32, dsa.y as u32);
        min_top_dot_g = min_top_dot_g.min(p[1]);
    }
    assert!(
        min_corner_g < 220 && min_top_dot_g < 220 && min_corner_g.abs_diff(min_top_dot_g) <= 20,
        "DottedSeamAlpha33M TL dot must match single-pass 0.5-alpha Top dot (no 0.75 double overdraw), got corner_g={min_corner_g} top_g={min_top_dot_g}"
    );
    assert_eq!(
        px.at((dsa.x + 12.0) as u32, (dsa.y + 12.0) as u32),
        bgra([255, 255, 255, 255]),
        "DottedSeamAlpha33M interior must stay pure white (no stray diagonal from origin)"
    );

    // 5. CollinearConic3px: x=20 (< 87px) is blue-dominant (-X ray), x=120 (> 87px) is red-dominant (+X ray).
    let cc3 = sc
        .node(snap.find_label("CollinearConic3px").unwrap().id())
        .unwrap()
        .rect();
    let p_cc_l = px.at((cc3.x + 20.0) as u32, (cc3.y + 12.0) as u32);
    let p_cc_r = px.at((cc3.x + 120.0) as u32, (cc3.y + 12.0) as u32);
    assert!(
        p_cc_l[0] > p_cc_l[2] + 60 && p_cc_r[2] > p_cc_r[0] + 60,
        "CollinearConic3px must switch from blue-dominant (<87px) to red-dominant (>87px), got left={p_cc_l:?} right={p_cc_r:?}"
    );

    // 6. AnchoredTileRep: -33554432px background-position with 4px tile preserves crisp alternating red & blue stripes!
    let atr = sc
        .node(snap.find_label("AnchoredTileRep").unwrap().id())
        .unwrap()
        .rect();
    let (mut atr_r, mut atr_b) = (false, false);
    for dx in 0..40 {
        let p = px.at((atr.x + dx as f32) as u32, (atr.y + 12.0) as u32);
        if p[2] > 200 && p[0] < 50 {
            atr_r = true;
        }
        if p[0] > 200 && p[2] < 50 {
            atr_b = true;
        }
    }
    assert!(
        atr_r && atr_b,
        "AnchoredTileRep at -33554432px must preserve crisp 2px red / 2px blue stripes (r={atr_r}, b={atr_b})"
    );
}

#[test]
fn s03_lut_pad_visible_clip_tiny_conic_sibling_repeat_and_far_radial() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn LutPadAndFarRadialShowcase() -> MountResult<MountPlan> {
        view! {
            <view style="width: 660px; height: 320px; display: flex; flex-direction: column; gap: 8px; padding: 8px; background-color: #ffffff">
                <view style="display: flex; flex-direction: row; gap: 8px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="LeadingPadLut"
                        style="width: 200px; height: 40px; background-image: linear-gradient(to right, #ff0000 50%, #0000ff 50.01%, #00ff00 100%); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="TallRepeatLinWrap"
                        style="width: 200px; height: 60px; overflow: hidden; background-color: #ffffff"
                    >
                        <view
                            style="width: 200px; height: 100000px; background-image: linear-gradient(to bottom, #ff0000 0px, #ff0000 20px, #ffffff 20px, #ffffff 100%)"
                        />
                    </view>
                    <view
                        aria:label="TallRepeatRadWrap"
                        style="width: 200px; height: 60px; overflow: hidden; background-color: #ffffff"
                    >
                        <view
                            style="width: 200px; height: 100000px; background-image: radial-gradient(circle 50000px at 100px 30px, #ff0000 10px, #0000ff 10px, #00ff00 100%)"
                        />
                    </view>
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; align-items: flex-start; background-color: #ffffff">
                    <view
                        aria:label="OffCenterConicBand"
                        style="width: 200px; height: 200px; background-image: conic-gradient(at -50000px 100px, #ff0000 0deg, #ff0000 89.95deg, #0000ff 89.95deg, #0000ff 89.98deg, #00ff00 89.98deg, #00ff00 360deg); background-repeat: no-repeat"
                    />
                    <view style="display: flex; flex-direction: column; gap: 8px; background-color: #ffffff">
                        <view
                            aria:label="BigTileSiblingRepLin"
                            style="width: 200px; height: 40px; background-image: repeating-linear-gradient(to right, #ff0000 0px, #0000ff 2px); background-size: 20000000px 40px; background-position: 100px 0px; background-repeat: repeat"
                        />
                        <view
                            aria:label="FarCenterRadialSmooth8px"
                            style="width: 120px; height: 20px; background-image: radial-gradient(circle 3px at -28193828px 50%, #ff0000 28203328px, #0000ff 28203336px); background-size: 19000px 20px; background-repeat: repeat-y; background-position: -9440px 0px"
                        />
                        <view
                            aria:label="FarCenterRadial3px"
                            style="width: 100px; height: 40px; background-image: radial-gradient(circle 100px at -33554400px 20px, #ff0000 33554410px, #0000ff 33554413px); background-repeat: no-repeat"
                        />
                    </view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <LutPadAndFarRadialShowcase /> })
        .expect("mount lut pad");
    let snap = app.presentation().expect("lut pad snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(660.0, 320.0, 1.0).expect("vp lut pad"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc lut pad");
    let px = render(&context, &sc, format, 660, 320);

    // 1. LeadingPadLut preserves pure red across x < 100 (no LUT[0] overwrite by blue).
    let lpl = sc
        .node(snap.find_label("LeadingPadLut").unwrap().id())
        .unwrap()
        .rect();
    let p_lpl_lead = px.at((lpl.x + 20.0) as u32, (lpl.y + 20.0) as u32);
    assert!(
        p_lpl_lead[2] > 245 && p_lpl_lead[1] < 10 && p_lpl_lead[0] < 10,
        "LeadingPadLut leading pad must stay pure red, got {p_lpl_lead:?}"
    );
    let p_lpl_blue = px.at((lpl.x + 104.0) as u32, (lpl.y + 20.0) as u32);
    assert!(
        p_lpl_blue[0] > 200 && p_lpl_blue[2] < 20,
        "LeadingPadLut past 50.01% must be blue-dominant, got {p_lpl_blue:?}"
    );
    let p_lpl_green = px.at((lpl.x + 196.0) as u32, (lpl.y + 20.0) as u32);
    assert!(
        p_lpl_green[1] > 230 && p_lpl_green[2] < 20,
        "LeadingPadLut near 100% must be green, got {p_lpl_green:?}"
    );

    // 2. TallRepeatLin (100000px default-repeat) preserves 20px red header band.
    let trl = sc
        .node(snap.find_label("TallRepeatLinWrap").unwrap().id())
        .unwrap()
        .rect();
    let p_trl_top = px.at((trl.x + 100.0) as u32, (trl.y + 10.0) as u32);
    let p_trl_bot = px.at((trl.x + 100.0) as u32, (trl.y + 30.0) as u32);
    assert!(
        p_trl_top[2] > 245 && p_trl_top[1] < 10 && p_trl_top[0] < 10,
        "TallRepeatLin top 20px must be pure red, got {p_trl_top:?}"
    );
    assert!(
        p_trl_bot[2] > 245 && p_trl_bot[1] > 245 && p_trl_bot[0] > 245,
        "TallRepeatLin below 20px must be pure white, got {p_trl_bot:?}"
    );

    // 3. TallRepeatRad (100000px default-repeat) preserves 10px red center disk.
    let trr = sc
        .node(snap.find_label("TallRepeatRadWrap").unwrap().id())
        .unwrap()
        .rect();
    let p_trr_center = px.at((trr.x + 100.0) as u32, (trr.y + 30.0) as u32);
    let p_trr_ring = px.at((trr.x + 125.0) as u32, (trr.y + 30.0) as u32);
    assert!(
        p_trr_center[2] > 245 && p_trr_center[0] < 10,
        "TallRepeatRad 10px center disk must be pure red, got {p_trr_center:?}"
    );
    assert!(
        p_trr_ring[0] > 200 && p_trr_ring[2] < 20,
        "TallRepeatRad outside 10px must be blue-dominant, got {p_trr_ring:?}"
    );

    // 4. OffCenterConicBand preserves 0.03deg blue band around y=65.
    let ocb = sc
        .node(snap.find_label("OffCenterConicBand").unwrap().id())
        .unwrap()
        .rect();
    let p_ocb_top = px.at((ocb.x + 100.0) as u32, (ocb.y + 30.0) as u32);
    let p_ocb_band = px.at((ocb.x + 100.0) as u32, (ocb.y + 65.0) as u32);
    let p_ocb_bot = px.at((ocb.x + 100.0) as u32, (ocb.y + 140.0) as u32);
    assert!(
        p_ocb_top[2] > 245 && p_ocb_top[0] < 10,
        "OffCenterConicBand top must be red, got {p_ocb_top:?}"
    );
    assert!(
        p_ocb_band[0] > 245 && p_ocb_band[2] < 10 && p_ocb_band[1] < 10,
        "OffCenterConicBand 89.95..89.98deg band must be pure blue, got {p_ocb_band:?}"
    );
    assert!(
        p_ocb_bot[1] > 245 && p_ocb_bot[2] < 10,
        "OffCenterConicBand bottom must be green, got {p_ocb_bot:?}"
    );

    // 5. BigTileSiblingRepLin preserves crisp 2px alternating stripes on BOTH Tile -1 (x<100) and Tile 0 (x>100).
    // Pixel centers x=k+0.5 sample t=0.25 (r~191, b~64) and t=0.75 (r~64, b~191).
    let bts = sc
        .node(snap.find_label("BigTileSiblingRepLin").unwrap().id())
        .unwrap()
        .rect();
    for (side, range) in [
        ("left sibling tile", 10u32..90),
        ("right primary tile", 110..190),
    ] {
        let (mut max_r, mut min_r, mut max_b, mut min_b) = (0u8, 255u8, 0u8, 255u8);
        for dx in range {
            let p = px.at(bts.x as u32 + dx, (bts.y + 20.0) as u32);
            max_r = max_r.max(p[2]);
            min_r = min_r.min(p[2]);
            max_b = max_b.max(p[0]);
            min_b = min_b.min(p[0]);
        }
        assert!(
            max_r >= 180 && min_r <= 75 && max_b >= 180 && min_b <= 75,
            "BigTileSiblingRepLin {side} must alternate t=0.25/0.75 red & blue (r={min_r}..{max_r}, b={min_b}..{max_b})"
        );
    }

    // 6. FarCenterRadialSmooth8px renders smooth 8px blend (no 5-band f32 quantization).
    let fcr8 = sc
        .node(snap.find_label("FarCenterRadialSmooth8px").unwrap().id())
        .unwrap()
        .rect();
    let p_f8_l = px.at((fcr8.x + 50.0) as u32, (fcr8.y + 10.0) as u32);
    let p_f8_r = px.at((fcr8.x + 75.0) as u32, (fcr8.y + 10.0) as u32);
    assert!(
        p_f8_l[2] > 245 && p_f8_l[0] < 10,
        "left must be red, got {p_f8_l:?}"
    );
    assert!(
        p_f8_r[0] > 245 && p_f8_r[2] < 10,
        "right must be blue, got {p_f8_r:?}"
    );
    let mut prev_r = 255u8;
    for step in 0..8u32 {
        let p = px.at(fcr8.x as u32 + 60 + step, (fcr8.y + 10.0) as u32);
        let t_exp = (f64::from(step) + 0.5) / 8.0;
        let exp_r = ((1.0 - t_exp) * 255.0).round() as u8;
        let exp_b = (t_exp * 255.0).round() as u8;
        assert!(
            p[2].abs_diff(exp_r) <= 12 && p[0].abs_diff(exp_b) <= 12 && p[2] <= prev_r,
            "FarCenterRadialSmooth8px pixel x={} must follow smooth linear blend (exp r={exp_r} b={exp_b}), got {p:?}",
            60 + step
        );
        prev_r = p[2];
    }

    // 7. FarCenterRadial3px preserves crisp 3px transition at r=33.55M (not Solid).
    let fcr3 = sc
        .node(snap.find_label("FarCenterRadial3px").unwrap().id())
        .unwrap()
        .rect();
    let p_f3_l = px.at((fcr3.x + 4.0) as u32, (fcr3.y + 20.0) as u32);
    let p_f3_r = px.at((fcr3.x + 20.0) as u32, (fcr3.y + 20.0) as u32);
    assert!(
        p_f3_l[2] > 245 && p_f3_l[0] < 10 && p_f3_r[0] > 245 && p_f3_r[2] < 10,
        "FarCenterRadial3px must transition red->blue at x=10..13, got left={p_f3_l:?} right={p_f3_r:?}"
    );

    // 8. Phase-accurate adaptive TinyConic on 800x800 viewport over green backdrop (zero quad-seam cracks!).
    #[component]
    fn TinyConicSeamScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 800px; height: 800px; overflow: hidden; background-color: #00ff00">
                <view
                    style="width: 1600px; height: 1600px; background-image: repeating-conic-gradient(at -715797.5px 400px, #ff0000 0.0011%, #0000ff 0.004deg); background-repeat: no-repeat"
                />
            </view>
        }
    }
    let mut app_tc = Runtime::new();
    app_tc
        .mount(|| view! { <TinyConicSeamScene /> })
        .expect("mount tiny conic");
    let snap_tc = app_tc.presentation().expect("tiny conic snap");
    let mut cache_tc = SceneCache::new();
    let sc_tc = Scene::build_cached(
        &snap_tc,
        Viewport::new(800.0, 800.0, 1.0).expect("vp tc"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache_tc,
    )
    .expect("sc tc");
    let px_tc = render(&context, &sc_tc, format, 800, 800);

    let first_t = 0.000011_f64;
    let span = (0.004_f64 / 360.0) - first_t;
    // x >= 400 is strictly above the 0.5px Nyquist radius (r >= 716_197.5): verify exact analytical phase
    // at 4 interior-ramp points (avoiding the frac=0.9999997 wrap discontinuity at (400.5, 400.5))!
    for (sx, sy) in [(760u32, 650u32), (600, 760), (760, 760), (760, 40)] {
        let dx = (f64::from(sx) + 0.5) - (-715_797.5);
        let dy = (f64::from(sy) + 0.5) - 400.0;
        let t_ang = dx.atan2(-dy).to_degrees().rem_euclid(360.0) / 360.0;
        let frac = (t_ang - first_t).rem_euclid(span) / span;
        let exp_r = ((1.0 - frac) * 255.0).round() as u8;
        let exp_b = (frac * 255.0).round() as u8;
        let p = px_tc.at(sx, sy);
        assert!(
            p[2].abs_diff(exp_r) <= 12 && p[0].abs_diff(exp_b) <= 12 && p[1] < 5,
            "TinyConicPhaseAccurate at ({sx},{sy}) exp (r={exp_r}, g=0, b={exp_b}), got {p:?}"
        );
    }
    // x = 40 is below 0.5px Nyquist radius (period = 0.49975px < 0.5px): folds cleanly to 50/50 purple average.
    let p_sub = px_tc.at(40, 760);
    assert!(
        p_sub[2].abs_diff(128) <= 8 && p_sub[0].abs_diff(128) <= 8 && p_sub[1] < 5,
        "TinyConicPhaseAccurate sub-Nyquist cell (40,760) must fold to 50/50 purple, got {p_sub:?}"
    );
    // Verify zero green backdrop AA hairline cracks along all 100px quad boundaries.
    for b in [100u32, 200, 300, 400, 500, 600, 700] {
        for off in [b - 1, b] {
            for sample in (25u32..775).step_by(50) {
                let pv = px_tc.at(off, sample);
                let ph = px_tc.at(sample, off);
                assert!(
                    pv[1] < 5 && ph[1] < 5,
                    "quad boundary seam leaked green backdrop at b={b}, sample={sample}: pv={pv:?} ph={ph:?}"
                );
            }
        }
    }
}

#[test]
fn s03_gradient_overlay_far_radial_and_zero_seam_regressions() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    // Scene A: f64 calc lengths, per-layer cull with padding-top, tile_repeat LUT guard,
    //          far-radial adaptive subdivision, and radial/conic lut[0] leading overlays.
    #[component]
    fn GradientOverlayMainScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 820px; height: 420px; background-color: #ffffff; display: flex; flex-direction: column">
                <view style="display: flex; flex-direction: row">
                    <view
                        aria:label="MathF64Stop"
                        style="width: 100px; height: 40px; overflow: hidden; background-color: #ffffff"
                    >
                        <view style="width: 10px; height: 40px; transform: scale(10, 1); transform-origin: 0 0; background-image: linear-gradient(90deg, #ff0000 0px, #ff0000 min(100%, 33554431px), #0000ff min(100%, 33554431px)); background-size: 33554432px 40px; background-position: -33554422px 0px; background-repeat: no-repeat" />
                    </view>
                    <view
                        aria:label="LayerCullWrap"
                        style="width: 80px; height: 48px; padding-top: 8px; overflow: hidden; background-color: #00ff00"
                    >
                        <view style="width: 80px; height: 100000px; background-image: linear-gradient(to bottom, #ff0000 0px 20px, #ffffff 20px 100%)" />
                    </view>
                    <view
                        aria:label="FarRadialNonRep"
                        style="width: 100px; height: 100px; background-color: #00ff00; background-image: radial-gradient(ellipse 100px 1px at -33554428px 50px, #ff0000 33554428px, #0000ff 33554432px); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="FarRadialRep"
                        style="width: 100px; height: 100px; background-color: #00ff00; background-image: repeating-radial-gradient(ellipse 100px 2px at -20000000px 50px, #ff0000 0px, #0000ff 2px); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="RadialCore1px"
                        style="width: 40px; height: 40px; overflow: hidden; background-color: #ffffff"
                    >
                        <view style="width: 8192px; height: 8192px; margin-left: -4076px; margin-top: -4076px; background-image: radial-gradient(circle 5000px at center, #ff0000 1px, #0000ff 1px, #00ff00 5000px); background-repeat: no-repeat" />
                    </view>
                    <view
                        aria:label="ConicWedge024"
                        style="width: 60px; height: 40px; overflow: hidden; background-color: #ffffff"
                    >
                        <view style="width: 8192px; height: 8192px; margin-left: -4076px; background-image: conic-gradient(from 0deg, #ff0000 0%, #0000ff 0.024%, #00ff00 100%); background-repeat: no-repeat" />
                    </view>
                </view>
                <view
                    aria:label="TileRepeatLut"
                    style="width: 800px; height: 100px; background-image: linear-gradient(90deg, #ff0000 100px, #0000ff 100px); background-size: 2000000px 100px; background-position: 100px 0px; background-repeat: repeat"
                />
                <view style="display: flex; flex-direction: row">
                    <view
                        aria:label="Conic45Ramp"
                        style="width: 200px; height: 200px; background-image: conic-gradient(at -200000px 200200px, #ff0000 44.995deg, #0000ff 45.005deg); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="ConicSeamAxis"
                        style="width: 400px; height: 200px; background-image: repeating-conic-gradient(from 0deg at 200px 200000px, #ff0000 0deg, #0000ff 1.08deg); background-repeat: no-repeat"
                    />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <GradientOverlayMainScene /> })
        .expect("mount overlay main");
    let snap = app.presentation().expect("overlay main snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(820.0, 420.0, 1.0).expect("vp overlay main"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc overlay main");
    let px = render(&context, &sc, format, 820, 420);

    // 1. MathF64Stop: left red (33554424px < 33554431px), right blue (33554431.5px > 33554431px).
    let mr = sc
        .node(snap.find_label("MathF64Stop").unwrap().id())
        .unwrap()
        .rect();
    let p_ml = px.at((mr.x + 20.0) as u32, (mr.y + 20.0) as u32);
    let p_mr = px.at((mr.x + 95.0) as u32, (mr.y + 20.0) as u32);
    assert!(
        p_ml[2] > 245 && p_ml[0] < 10 && p_mr[0] > 245 && p_mr[2] < 10,
        "MathF64Stop must preserve 1px transition at 2^25-1..2^25, got left={p_ml:?} right={p_mr:?}"
    );

    // 2. LayerCullWrap: padding-top 8px keeps top 20px red band intact.
    let lr = sc
        .node(snap.find_label("LayerCullWrap").unwrap().id())
        .unwrap()
        .rect();
    let p_lt = px.at((lr.x + 40.0) as u32, (lr.y + 14.0) as u32);
    let p_lb = px.at((lr.x + 40.0) as u32, (lr.y + 36.0) as u32);
    assert!(
        p_lt[2] > 245
            && p_lt[1] < 10
            && p_lt[0] < 10
            && p_lb[0] > 245
            && p_lb[1] > 245
            && p_lb[2] > 245,
        "LayerCullWrap must keep 20px red band under padding-top:8px, got top={p_lt:?} bot={p_lb:?}"
    );

    // 3. FarRadialNonRep & FarRadialRep: smooth ramp/stripes with zero green backdrop leaks.
    let frn = sc
        .node(snap.find_label("FarRadialNonRep").unwrap().id())
        .unwrap()
        .rect();
    let p_frn_l = px.at((frn.x + 1.0) as u32, (frn.y + 50.0) as u32);
    let p_frn_r = px.at((frn.x + 10.0) as u32, (frn.y + 50.0) as u32);
    assert!(
        p_frn_l[2] > 150 && p_frn_l[1] < 5 && p_frn_r[0] > 245 && p_frn_r[1] < 5,
        "FarRadialNonRep must transition red->blue across x=0..4, got left={p_frn_l:?} right={p_frn_r:?}"
    );
    let frr = sc
        .node(snap.find_label("FarRadialRep").unwrap().id())
        .unwrap()
        .rect();
    let mut frr_max_r = 0u8;
    let mut frr_max_b = 0u8;
    let mut frr_min_r = 255u8;
    let mut frr_min_b = 255u8;
    for y in 10u32..90 {
        for x in 10u32..90 {
            let p = px.at((frr.x as u32) + x, (frr.y as u32) + y);
            assert!(
                p[1] < 5,
                "FarRadialRep leaked green backdrop at ({x},{y}): {p:?}"
            );
            frr_max_r = frr_max_r.max(p[2]);
            frr_max_b = frr_max_b.max(p[0]);
            frr_min_r = frr_min_r.min(p[2]);
            frr_min_b = frr_min_b.min(p[0]);
        }
    }
    // 2px linear period sampled at pixel centers oscillates between ~191/64 and ~64/191 (not solid 128/128).
    assert!(
        frr_max_r >= 185 && frr_max_b >= 185 && frr_min_r <= 70 && frr_min_b <= 70,
        "FarRadialRep must render distinct repeating red/blue stripes, got r=[{frr_min_r}..{frr_max_r}] b=[{frr_min_b}..{frr_max_b}]"
    );

    // 4. RadialCore1px: center pixel red, 3px out blue.
    let rcr = sc
        .node(snap.find_label("RadialCore1px").unwrap().id())
        .unwrap()
        .rect();
    let p_rc_c = px.at((rcr.x + 20.0) as u32, (rcr.y + 20.0) as u32);
    let p_rc_o = px.at((rcr.x + 23.0) as u32, (rcr.y + 20.0) as u32);
    assert!(
        p_rc_c[2] > 200 && p_rc_c[0] < 60 && p_rc_o[0] > 240 && p_rc_o[2] < 10,
        "RadialCore1px center must be red and r=3px blue, got center={p_rc_c:?} out={p_rc_o:?}"
    );

    // 5. ConicWedge024: left of 0deg seam green, 0+ red, mid purple, past 0.024% blue.
    let cwr = sc
        .node(snap.find_label("ConicWedge024").unwrap().id())
        .unwrap()
        .rect();
    let p_cw_l = px.at((cwr.x + 14.0) as u32, (cwr.y + 10.0) as u32);
    let p_cw_0 = px.at((cwr.x + 20.0) as u32, (cwr.y + 10.0) as u32);
    let p_cw_m = px.at((cwr.x + 23.0) as u32, (cwr.y + 10.0) as u32);
    let p_cw_b = px.at((cwr.x + 30.0) as u32, (cwr.y + 10.0) as u32);
    assert!(
        p_cw_l[1] > 240
            && p_cw_l[2] < 10
            && p_cw_0[2] > 200
            && p_cw_0[1] < 10
            && p_cw_m[2] > 80
            && p_cw_m[0] > 80
            && p_cw_b[0] > 240
            && p_cw_b[2] < 10,
        "ConicWedge024 must preserve 0%..0.024% red->blue wedge: l={p_cw_l:?} c0={p_cw_0:?} mid={p_cw_m:?} blue={p_cw_b:?}"
    );

    // 6. TileRepeatLut: x=50 blue, x=150 red, x=250 blue.
    let trl = sc
        .node(snap.find_label("TileRepeatLut").unwrap().id())
        .unwrap()
        .rect();
    let p_tr_0 = px.at((trl.x + 50.0) as u32, (trl.y + 50.0) as u32);
    let p_tr_1 = px.at((trl.x + 150.0) as u32, (trl.y + 50.0) as u32);
    let p_tr_2 = px.at((trl.x + 250.0) as u32, (trl.y + 50.0) as u32);
    assert!(
        p_tr_0[0] > 245
            && p_tr_0[2] < 10
            && p_tr_1[2] > 245
            && p_tr_1[0] < 10
            && p_tr_2[0] > 245
            && p_tr_2[2] < 10,
        "TileRepeatLut must show blue/red/blue across tile seam, got {p_tr_0:?} {p_tr_1:?} {p_tr_2:?}"
    );

    // 7. Conic45Ramp: smooth monotonic ramp across 45deg (no octant jump).
    let c45 = sc
        .node(snap.find_label("Conic45Ramp").unwrap().id())
        .unwrap()
        .rect();
    let p_45_a = px.at((c45.x + 40.0) as u32, (c45.y + 40.0) as u32);
    let p_45_m = px.at((c45.x + 100.0) as u32, (c45.y + 100.0) as u32);
    let p_45_b = px.at((c45.x + 160.0) as u32, (c45.y + 160.0) as u32);
    assert!(
        p_45_a[2] > 240
            && p_45_a[0] < 10
            && p_45_m[2].abs_diff(128) <= 25
            && p_45_m[0].abs_diff(128) <= 25
            && p_45_b[0] > 240
            && p_45_b[2] < 10,
        "Conic45Ramp must interpolate smoothly through 45deg, got a={p_45_a:?} m={p_45_m:?} b={p_45_b:?}"
    );

    // 8. ConicSeamAxis: crisp discontinuity across x=200 (left t->1- phase=1/3 purple-red, right t->0+ red).
    let csa = sc
        .node(snap.find_label("ConicSeamAxis").unwrap().id())
        .unwrap()
        .rect();
    let p_sa_l = px.at((csa.x + 198.0) as u32, (csa.y + 100.0) as u32);
    let p_sa_r = px.at((csa.x + 202.0) as u32, (csa.y + 100.0) as u32);
    assert!(
        p_sa_r[2] > 235 && p_sa_r[0] < 20 && p_sa_l[0] > 65 && p_sa_l[2] > 140,
        "ConicSeamAxis must preserve 0deg/360deg discontinuity, got left={p_sa_l:?} right={p_sa_r:?}"
    );

    // Scene B: Zero-seam compositing under translateY(0.5px), rotate(37deg), and semi-transparent stops.
    #[component]
    fn ZeroSeamConicScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 800px; height: 800px; overflow: hidden; background-color: #00ff00">
                <view
                    style="width: 1600px; height: 1600px; transform: translateY(0.5px); background-image: repeating-conic-gradient(at -715797.5px 400px, #ff0000 0.0011%, #0000ff 0.004deg); background-repeat: no-repeat"
                />
            </view>
        }
    }
    let mut app_zs = Runtime::new();
    app_zs
        .mount(|| view! { <ZeroSeamConicScene /> })
        .expect("mount zero seam");
    let snap_zs = app_zs.presentation().expect("zero seam snap");
    let mut cache_zs = SceneCache::new();
    let sc_zs = Scene::build_cached(
        &snap_zs,
        Viewport::new(800.0, 800.0, 1.0).expect("vp zero seam"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache_zs,
    )
    .expect("sc zero seam");
    let px_zs = render(&context, &sc_zs, format, 800, 800);
    for b in [100u32, 200, 300, 400, 500, 600, 700] {
        for off in [b - 1, b, b + 1] {
            for sample in (25u32..775).step_by(50) {
                let ph = px_zs.at(sample, off);
                let pv = px_zs.at(off, sample);
                assert!(
                    ph[1] < 5 && pv[1] < 5,
                    "translateY(0.5px) TinyConic leaked green backdrop at b={b} off={off} s={sample}: ph={ph:?} pv={pv:?}"
                );
            }
        }
    }
    let p_corner = px_zs.at(400, 400);
    assert!(
        p_corner[1] < 5,
        "4-way corner (400,400) under translateY(0.5px) leaked green: {p_corner:?}"
    );

    #[component]
    fn ZeroSeamSemiRotScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 800px; height: 800px; display: flex; flex-direction: row; background-color: #00ff00">
                <view style="width: 400px; height: 800px; overflow: hidden; background-color: #00ff00">
                    <view
                        style="width: 1600px; height: 1600px; transform: translateY(0.5px); background-image: repeating-conic-gradient(at -715797.5px 400px, rgba(255, 0, 0, 0.5) 0.0011%, rgba(0, 0, 255, 0.5) 0.004deg); background-repeat: no-repeat"
                    />
                </view>
                <view style="width: 400px; height: 800px; overflow: hidden; background-color: #00ff00">
                    <view
                        style="width: 1600px; height: 1600px; margin-left: -400px; margin-top: -200px; transform: rotate(37deg); background-image: repeating-conic-gradient(at -715797.5px 400px, #ff0000 0.0011%, #0000ff 0.004deg); background-repeat: no-repeat"
                    />
                </view>
            </view>
        }
    }
    let mut app_sr = Runtime::new();
    app_sr
        .mount(|| view! { <ZeroSeamSemiRotScene /> })
        .expect("mount semi rot");
    let snap_sr = app_sr.presentation().expect("semi rot snap");
    let mut cache_sr = SceneCache::new();
    let sc_sr = Scene::build_cached(
        &snap_sr,
        Viewport::new(800.0, 800.0, 1.0).expect("vp semi rot"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache_sr,
    )
    .expect("sc semi rot");
    let px_sr = render(&context, &sc_sr, format, 800, 800);
    // Semi-transparent 50% paint over green backdrop: G must stay ~128 across y=398..=402 (zero double-blend/leak).
    for y in 398u32..=402 {
        let p = px_sr.at(250, y);
        assert!(
            p[1].abs_diff(128) <= 6,
            "semi-transparent translateY(0.5px) seam spike at (250,{y}): {p:?}"
        );
    }
    // Rotated 37deg opaque TinyConic: interior region must have zero green cracks.
    for y in (200u32..600).step_by(20) {
        for x in (480u32..720).step_by(20) {
            let p = px_sr.at(x, y);
            assert!(
                p[1] < 5,
                "rotate(37deg) TinyConic leaked green backdrop at ({x},{y}): {p:?}"
            );
        }
    }
}

#[test]
fn s03_group_opacity_pill_radius_and_conic_wedge_regressions() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    // Scene 1: Group opacity, ::placeholder background-color, pill 9999px, provable RadialCore,
    // tiled translateX(0.5px) linear/radial/conic, seam-crossing conic, centered narrow radial, and 0.0001% hints.
    #[component]
    fn GroupOpacityAndPillScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 820px; height: 520px; background-color: #000000; display: flex; flex-direction: column">
                <view style="display: flex; flex-direction: row; background-color: #000000">
                    <view
                        aria:label="GroupOpacityBg"
                        style="width: 60px; height: 60px; opacity: 0.5; background-color: #ff0000; background-image: linear-gradient(#0000ff, #0000ff)"
                    />
                    <view
                        aria:label="GroupOpacityBorder"
                        style="width: 60px; height: 60px; opacity: 0.5; background-color: #ff0000; border: 10px solid #00ff00"
                    />
                    <text-input
                        aria:label="PlaceholderBg"
                        placeholder="H"
                        class="placeholder:bg-[#ffff00] placeholder:text-[#ff0000] placeholder:opacity-50"
                        style="width: 100px; height: 40px; padding: 8px; background-color: #0000ff; border-width: 0px"
                    />
                    <view style="width: 40px; height: 20px; background-color: #00ff00">
                        <view
                            aria:label="Pill9999"
                            style="width: 40px; height: 20px; background-color: #ff0000; border-radius: 9999px"
                        />
                    </view>
                    <view style="width: 60px; height: 60px; background-color: #00ff00">
                        <view
                            aria:label="RadialCoreOpaque"
                            style="width: 60px; height: 60px; background-size: 5000px 5000px; background-position: -4998px -4998px; background-repeat: repeat; background-image: radial-gradient(circle 5000px at 30px 30px, #ff0000 2px, #0000ff 2px, #00ff00 5000px)"
                        />
                    </view>
                    <view style="width: 60px; height: 60px; overflow: hidden; background-color: #00ff00">
                        <view
                            aria:label="RadialCoreSemiFrac"
                            style="width: 60px; height: 60px; transform: translateY(0.5px); background-size: 5000px 5000px; background-position: -4998px -4998px; background-repeat: repeat; background-image: radial-gradient(circle 5000px at 30px 30px, rgba(255, 0, 0, 0.5) 2px, rgba(0, 0, 255, 0.5) 2px, rgba(0, 0, 255, 0.5) 5000px)"
                        />
                    </view>
                    <view
                        aria:label="SeamCrossingConic"
                        style="width: 100px; height: 100px; background-image: conic-gradient(at 50px 100000px, #ff0000 359.999deg, #0000ff 360deg); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="CenteredNarrowRadial"
                        style="width: 160px; height: 160px; background-image: radial-gradient(circle 1px, #ff0000 50px, #0000ff 5000.0001%)"
                    />
                </view>
                <view style="display: flex; flex-direction: row">
                    <view style="width: 400px; height: 180px; background-color: #00ff00; display: flex; flex-direction: column">
                        <view
                            aria:label="TileLinear3005"
                            style="width: 400px; height: 60px; background-image: linear-gradient(90deg, #ff0000 20%, #0000ff 80%); background-size: 300.5px 60px; background-repeat: repeat"
                        />
                        <view style="width: 400px; height: 60px; overflow: hidden; background-color: #00ff00">
                            <view
                                aria:label="TileRadialFrac"
                                style="width: 400px; height: 60px; transform: translateX(0.5px); background-image: radial-gradient(#ff0000, #0000ff); background-size: 100px 60px; background-repeat: repeat"
                            />
                        </view>
                        <view style="width: 400px; height: 60px; overflow: hidden; background-color: #00ff00">
                            <view
                                aria:label="TileConicFrac"
                                style="width: 400px; height: 60px; transform: translateX(0.5px); background-image: conic-gradient(#ff0000, #0000ff); background-size: 100px 60px; background-repeat: repeat"
                            />
                        </view>
                    </view>
                    <view style="display: flex; flex-direction: column">
                        <view
                            aria:label="HintTinyLow"
                            style="width: 200px; height: 40px; background-image: linear-gradient(90deg, #ff0000 0%, 0.0001%, #0000ff 100%)"
                        />
                        <view
                            aria:label="HintTinyHigh"
                            style="width: 200px; height: 40px; background-image: linear-gradient(90deg, #ff0000 0%, 99.9999%, #0000ff 100%)"
                        />
                    </view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <GroupOpacityAndPillScene /> })
        .expect("mount c18 main");
    let snap = app.presentation().expect("c18 main snap");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("c18 cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(820.0, 520.0, 1.0).expect("vp c18 main"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc c18 main");
    let px = render(&context, &sc, format, 820, 520);

    // 1. Intra-element group opacity: zero bleed of lower layer through opaque top layer/border.
    let gob = sc
        .node(snap.find_label("GroupOpacityBg").unwrap().id())
        .unwrap()
        .rect();
    let p_gob = px.at((gob.x + 30.0) as u32, (gob.y + 30.0) as u32);
    assert!(
        p_gob[2] <= 2 && p_gob[1] <= 2 && p_gob[0].abs_diff(128) <= 4,
        "GroupOpacityBg must composite opaque top blue at 50% over black with zero red bleed, got {p_gob:?}"
    );
    let gbd = sc
        .node(snap.find_label("GroupOpacityBorder").unwrap().id())
        .unwrap()
        .rect();
    let p_gbd = px.at((gbd.x + 5.0) as u32, (gbd.y + 30.0) as u32);
    let p_gbd_mid = px.at((gbd.x + 30.0) as u32, (gbd.y + 30.0) as u32);
    assert!(
        p_gbd[2] <= 2
            && p_gbd[0] <= 2
            && p_gbd[1].abs_diff(128) <= 4
            && p_gbd_mid[2].abs_diff(128) <= 4
            && p_gbd_mid[1] <= 2,
        "GroupOpacityBorder must composite opaque border+bg as atomic 50% group over black, got border={p_gbd:?} mid={p_gbd_mid:?}"
    );

    // 2. ::placeholder { background-color } blends over content box only; 9999px stays pill on 40x20.
    let ph = sc
        .node(snap.find_label("PlaceholderBg").unwrap().id())
        .unwrap()
        .rect();
    let p_ph_pad = px.at((ph.x + 4.0) as u32, (ph.y + 20.0) as u32);
    let p_ph_cnt = px.at((ph.x + 80.0) as u32, (ph.y + 20.0) as u32);
    assert!(
        p_ph_pad[0] > 245
            && p_ph_pad[2] < 5
            && p_ph_cnt[2].abs_diff(128) <= 8
            && p_ph_cnt[1].abs_diff(128) <= 8
            && p_ph_cnt[0].abs_diff(128) <= 8,
        "::placeholder background-color must fill content box at 50% yellow over blue, pad={p_ph_pad:?} cnt={p_ph_cnt:?}"
    );
    let pill = sc
        .node(snap.find_label("Pill9999").unwrap().id())
        .unwrap()
        .rect();
    let p_pill_c = px.at((pill.x + 1.0) as u32, (pill.y + 1.0) as u32);
    let p_pill_m = px.at((pill.x + 20.0) as u32, (pill.y + 10.0) as u32);
    assert!(
        p_pill_c[1] > 240 && p_pill_c[2] < 10 && p_pill_m[2] > 245 && p_pill_m[1] < 10,
        "9999px radius on 40x20 must remain a pill, corner={p_pill_c:?} mid={p_pill_m:?}"
    );

    // 3. Provable RadialCore (opaque + semi-transparent under translateY(0.5px)): zero c^2 / EvenOdd(2c) bleed.
    let rco = sc
        .node(snap.find_label("RadialCoreOpaque").unwrap().id())
        .unwrap()
        .rect();
    let p_rco_c = px.at((rco.x + 32.0) as u32, (rco.y + 32.0) as u32);
    let p_rco_o = px.at((rco.x + 40.0) as u32, (rco.y + 32.0) as u32);
    let p_rco_s = px.at((rco.x + 2.0) as u32, (rco.y + 32.0) as u32);
    assert!(
        p_rco_c[2] > 230
            && p_rco_c[0] < 25
            && p_rco_o[0] > 240
            && p_rco_o[2] < 10
            && p_rco_s[1] < 10,
        "provable RadialCoreOpaque must render red core + blue base + seamless tile edge: c={p_rco_c:?} o={p_rco_o:?} s={p_rco_s:?}"
    );
    let rcs = sc
        .node(snap.find_label("RadialCoreSemiFrac").unwrap().id())
        .unwrap()
        .rect();
    let p_rcs_c = px.at((rcs.x + 32.0) as u32, (rcs.y + 32.0) as u32);
    let p_rcs_o = px.at((rcs.x + 40.0) as u32, (rcs.y + 32.0) as u32);
    let p_rcs_seam = px.at((rcs.x + 40.0) as u32, (rcs.y + 2.0) as u32);
    assert!(
        p_rcs_c[2].abs_diff(128) <= 12
            && p_rcs_c[1].abs_diff(128) <= 12
            && p_rcs_o[0].abs_diff(128) <= 10
            && p_rcs_o[1].abs_diff(128) <= 10
            && p_rcs_seam[1].abs_diff(128) <= 10,
        "RadialCoreSemiFrac must avoid c^2 / EvenOdd(2c) / tile-seam bleed: c={p_rcs_c:?} o={p_rcs_o:?} seam={p_rcs_seam:?}"
    );

    // 4. Seam-crossing non-repeating conic (359.999..360deg).
    let scc = sc
        .node(snap.find_label("SeamCrossingConic").unwrap().id())
        .unwrap()
        .rect();
    let p_sc_45 = px.at((scc.x + 45.0) as u32, (scc.y + 50.0) as u32);
    let p_sc_49 = px.at((scc.x + 49.0) as u32, (scc.y + 50.0) as u32);
    let p_sc_51 = px.at((scc.x + 51.0) as u32, (scc.y + 50.0) as u32);
    assert!(
        p_sc_45[2] > 245
            && p_sc_45[0] < 5
            && p_sc_49[0].abs_diff(182) <= 6
            && p_sc_49[2].abs_diff(73) <= 6
            && p_sc_51[2] > 245
            && p_sc_51[0] < 5,
        "SeamCrossingConic must show crisp [359.999..360deg] band only on x=49 (center 49.5 -> B~182 R~73): 45={p_sc_45:?} 49={p_sc_49:?} 51={p_sc_51:?}"
    );

    // 5. Centered narrow non-repeating radial (50px..5000.0001% on circle 1px).
    let cnr = sc
        .node(snap.find_label("CenteredNarrowRadial").unwrap().id())
        .unwrap()
        .rect();
    let p_cnr_in = px.at((cnr.x + 80.0) as u32, (cnr.y + 80.0) as u32);
    let p_cnr_out = px.at((cnr.x + 140.0) as u32, (cnr.y + 80.0) as u32);
    assert!(
        p_cnr_in[2] > 245 && p_cnr_in[0] < 5 && p_cnr_out[0] > 245 && p_cnr_out[2] < 5,
        "CenteredNarrowRadial must keep red 50px core and blue outer field, in={p_cnr_in:?} out={p_cnr_out:?}"
    );

    // 6. Tiled translateX(0.5px) linear (300.5px), radial, conic: zero green backdrop seam leaks.
    for label in ["TileLinear3005", "TileRadialFrac", "TileConicFrac"] {
        let r = sc
            .node(snap.find_label(label).unwrap().id())
            .unwrap()
            .rect();
        for x in 2u32..398 {
            let p = px.at((r.x as u32) + x, (r.y as u32) + 30);
            assert!(
                p[1] < 5,
                "{label} leaked green backdrop at tile seam x={x}: {p:?}"
            );
        }
    }

    // 7. Near-zero / near-one CSS hint curves (0.0001% & 99.9999%).
    let hlo = sc
        .node(snap.find_label("HintTinyLow").unwrap().id())
        .unwrap()
        .rect();
    let p_hlo = px.at((hlo.x + 20.0) as u32, (hlo.y + 20.0) as u32);
    assert!(
        (20..=36).contains(&p_hlo[2]) && (219..=235).contains(&p_hlo[0]),
        "0.0001% hint at 10% must evaluate to ~rgb(28,0,227), got {p_hlo:?}"
    );
    let hhi = sc
        .node(snap.find_label("HintTinyHigh").unwrap().id())
        .unwrap()
        .rect();
    let p_hhi = px.at((hhi.x + 180.0) as u32, (hhi.y + 20.0) as u32);
    assert!(
        p_hhi[2] > 245 && p_hhi[0] < 5,
        "99.9999% hint at 90% must stay pure red, got {p_hhi:?}"
    );

    // Scene 2: 3-piece rotated ConicWedge (from 45deg + translateY(0.5px)), centered RepeatingConicSweepFan,
    // and wide off-center NonRepeatingConic (134.98..135.02deg).
    #[component]
    fn ConicWedgeSeamScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 820px; height: 420px; background-color: #00ff00; display: flex; flex-direction: row">
                <view style="width: 400px; height: 400px; overflow: hidden; background-color: #00ff00">
                    <view
                        aria:label="ConicWedge45"
                        style="width: 400px; height: 400px; transform: translateY(0.5px); background-image: conic-gradient(from 45deg at 10% 90%, #ff0000 0%, #0000ff 0.024%, #00ff00 100%); background-repeat: no-repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: column">
                    <view
                        aria:label="SweepFan036"
                        style="width: 400px; height: 200px; background-size: 4000px 4000px; background-position: -3700px -300px; background-repeat: repeat; background-image: repeating-conic-gradient(from 0deg at 50% 50%, #ff0000 0deg, #0000ff 0.36deg)"
                    />
                    <view
                        aria:label="WideNonRep135"
                        style="width: 250px; height: 200px; background-size: 2400px 2400px; background-position: -2250px -2250px; background-repeat: repeat; background-image: conic-gradient(at -500px -500px, #ff0000 134.98deg, #0000ff 135.02deg)"
                    />
                </view>
            </view>
        }
    }

    let mut app2 = Runtime::new();
    app2.mount(|| view! { <ConicWedgeSeamScene /> })
        .expect("mount c18 conic");
    let snap2 = app2.presentation().expect("c18 conic snap");
    let mut cache2 = SceneCache::new();
    let sc2 = Scene::build_cached(
        &snap2,
        Viewport::new(820.0, 420.0, 1.0).expect("vp c18 conic"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sc c18 conic");
    let px2 = render(&context, &sc2, format, 820, 420);

    // 8a. ConicWedge45: strictly zero blue bleed on the counter-clockwise green side of the 45deg seam.
    let cw45 = sc2
        .node(snap2.find_label("ConicWedge45").unwrap().id())
        .unwrap()
        .rect();
    for d in (40u32..280).step_by(12) {
        let p_green_side = px2.at((cw45.x as u32) + 40 + d - 2, (cw45.y as u32) + 360 - d - 2);
        assert!(
            p_green_side[0] < 10 && p_green_side[1] > 230,
            "ConicWedge45 leaked blue onto 1- green side at d={d}: {p_green_side:?}"
        );
    }
    let p_cw_blue = px2.at((cw45.x as u32) + 330, (cw45.y as u32) + 84);
    assert!(
        p_cw_blue[0] > 235 && p_cw_blue[2] < 10,
        "ConicWedge45 past 0.024% must be blue, got {p_cw_blue:?}"
    );

    // 8b. SweepFan036: crisp alternating red/blue stripes across 45deg octant ray with zero green cracks.
    let fan = sc2
        .node(snap2.find_label("SweepFan036").unwrap().id())
        .unwrap()
        .rect();
    let mut fan_max_r = 0u8;
    let mut fan_max_b = 0u8;
    for y in 20u32..180 {
        for x in 20u32..280 {
            let p = px2.at((fan.x as u32) + x, (fan.y as u32) + y);
            assert!(
                p[1] < 5,
                "SweepFan036 leaked green backdrop along sector boundary at ({x},{y}): {p:?}"
            );
            fan_max_r = fan_max_r.max(p[2]);
            fan_max_b = fan_max_b.max(p[0]);
        }
    }
    assert!(
        fan_max_r > 220 && fan_max_b > 220,
        "SweepFan036 must render crisp alternating red/blue stripes across 45deg ray, got max_r={fan_max_r} max_b={fan_max_b}"
    );

    // 8c. WideNonRep135: monotonic red -> purple -> blue transition across 135deg with zero octant jump.
    let wnr = sc2
        .node(snap2.find_label("WideNonRep135").unwrap().id())
        .unwrap()
        .rect();
    let p_wnr_a = px2.at((wnr.x as u32) + 95, (wnr.y as u32) + 55);
    let p_wnr_m = px2.at((wnr.x as u32) + 75, (wnr.y as u32) + 75);
    let p_wnr_b = px2.at((wnr.x as u32) + 55, (wnr.y as u32) + 95);
    assert!(
        p_wnr_a[2] > 240
            && p_wnr_a[0] < 10
            && (90..=165).contains(&p_wnr_m[2])
            && (90..=165).contains(&p_wnr_m[0])
            && p_wnr_b[0] > 240
            && p_wnr_b[2] < 10,
        "WideNonRep135 must smoothly cross 135deg without octant jump: a={p_wnr_a:?} m={p_wnr_m:?} b={p_wnr_b:?}"
    );
}

#[test]
fn s03_gradient_hard_stop_fan_and_placeholder_opacity_regressions() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    // Scene 1: HugeTileLinear2M, Sub256LinearQuarterPx, SweepFan001Deg,
    // CenteredNonRep135 & MultiTileNonRep135, DenseSpaceSolid & DenseSpaceGrad, FarEllipticalWings.
    #[component]
    fn HardStopFanGradScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 820px; height: 520px; background-color: #000000; display: flex; flex-direction: column; gap: 6px; padding: 6px">
                <view
                    aria:label="HugeTileLinear2M"
                    style="width: 800px; height: 36px; background-image: linear-gradient(90deg, #ff0000 0, #0000ff 100px, #0000ff 100%); background-size: 2000000px 36px; background-position: 100px 0px; background-repeat: repeat"
                />
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #000000">
                    <view style="width: 300px; height: 32px; overflow: hidden; background-color: #00ff00">
                        <view
                            aria:label="Sub256LinearQuarterPx"
                            style="width: 300px; height: 32px; transform: translateX(0.4px); background-image: linear-gradient(90deg, #ff0000 0px, #0000ff 0.25px, #0000ff 256px); background-size: 256px 32px; background-repeat: repeat"
                        />
                    </view>
                    <view
                        aria:label="DenseSpaceSolid"
                        style="width: 20.15px; height: 20.15px; background-color: #000000; background-image: linear-gradient(90deg, #ff0000, #ff0000); background-size: 0.2px 0.2px; background-repeat: space"
                    />
                    <view
                        aria:label="DenseSpaceGrad"
                        style="width: 20.15px; height: 20.15px; background-color: #000000; background-image: linear-gradient(90deg, #ff0000, #0000ff); background-size: 0.2px 0.2px; background-repeat: space"
                    />
                    <view
                        aria:label="FarEllipticalWings"
                        style="width: 400px; height: 100px; background-color: #000000; background-size: 20000px 20000px; background-position: -9800px -19950px; background-repeat: repeat; background-image: repeating-radial-gradient(ellipse 3px 0.225px at 50% -0.5px, #ff0000 0px, #0000ff 6px)"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 8px; background-color: #00ff00">
                    <view style="width: 360px; height: 140px; overflow: hidden; background-color: #00ff00">
                        <view
                            aria:label="SweepFan001Deg"
                            style="width: 360px; height: 140px; background-size: 40000px 40000px; background-position: -39650px -19000px; background-repeat: repeat; background-image: repeating-conic-gradient(from 0deg at 50% 50%, #ff0000 0deg, #0000ff 0.01deg)"
                        />
                    </view>
                    <view style="width: 200px; height: 200px; overflow: hidden; background-color: #00ff00">
                        <view
                            aria:label="CenteredNonRep135"
                            style="width: 200px; height: 200px; background-repeat: no-repeat; background-image: conic-gradient(at 50% 50%, #ff0000 0deg, #ff0000 134.8deg, #0000ff 135.2deg, #0000ff 360deg)"
                        />
                    </view>
                    <view style="width: 200px; height: 200px; overflow: hidden; background-color: #00ff00">
                        <view
                            aria:label="MultiTileNonRep135"
                            style="width: 200px; height: 200px; background-size: 20000px 20000px; background-position: -19850px -19850px; background-repeat: repeat; background-image: conic-gradient(at 50% 50%, #ff0000 134.98deg, #0000ff 135.02deg)"
                        />
                    </view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <HardStopFanGradScene /> })
        .expect("mount c19 grad");
    let snap = app.presentation().expect("c19 grad snap");
    let mut cache = SceneCache::new();
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(820.0, 520.0, 1.0).expect("vp c19 grad"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc c19 grad");
    let px = render(&context, &sc, format, 820, 520);

    // 1. HugeTileLinear2M: Tile -1 pure blue, Tile 0 100px ramp red -> purple -> pure blue (NOT crushed to blue!).
    let g1 = sc
        .node(snap.find_label("HugeTileLinear2M").unwrap().id())
        .unwrap()
        .rect();
    let p_g1_50 = px.at((g1.x + 50.0) as u32, (g1.y + 18.0) as u32);
    let p_g1_102 = px.at((g1.x + 102.0) as u32, (g1.y + 18.0) as u32);
    let p_g1_150 = px.at((g1.x + 150.0) as u32, (g1.y + 18.0) as u32);
    let p_g1_220 = px.at((g1.x + 220.0) as u32, (g1.y + 18.0) as u32);
    assert!(
        p_g1_50[0] > 245
            && p_g1_50[2] < 10
            && p_g1_102[2] > 235
            && p_g1_102[0] < 20
            && (110..=145).contains(&p_g1_150[0])
            && (110..=145).contains(&p_g1_150[2])
            && p_g1_220[0] > 245
            && p_g1_220[2] < 10,
        "HugeTileLinear2M must render Tile-1 blue + Tile-0 100px ramp: 50={p_g1_50:?} 102={p_g1_102:?} 150={p_g1_150:?} 220={p_g1_220:?}"
    );

    // 2. Sub256LinearQuarterPx: Tile 1 clamped to [256, 300] samples pixel center 256.10 (t=0.40 on 0..0.25px ramp,
    //     0.60 tile-1 coverage + 0.40 tile-0 blue -> R~92..102, B~153..163, zero green seam), NOT crushed lut[0] (R~153, B~102)!
    let g2 = sc
        .node(snap.find_label("Sub256LinearQuarterPx").unwrap().id())
        .unwrap()
        .rect();
    let p_g2_seam = px.at((g2.x as u32) + 256, (g2.y as u32) + 16);
    assert!(
        (85..=115).contains(&p_g2_seam[2])
            && (140..=170).contains(&p_g2_seam[0])
            && p_g2_seam[1] < 5,
        "Sub256LinearQuarterPx must render true 0.25px red->blue ramp (R~92..102, B~153..163, zero green seam) at x=256, got {p_g2_seam:?}"
    );

    // 3. SweepFan001Deg: crisp alternating red/blue stripes across K=66 sector boundary with zero green seams.
    let g3 = sc
        .node(snap.find_label("SweepFan001Deg").unwrap().id())
        .unwrap()
        .rect();
    let mut g3_max_r = 0u8;
    let mut g3_max_b = 0u8;
    for y in 15u32..125 {
        for x in 20u32..260 {
            let p = px.at((g3.x as u32) + x, (g3.y as u32) + y);
            assert!(
                p[1] < 5,
                "SweepFan001Deg leaked green backdrop at ({x},{y}): {p:?}"
            );
            g3_max_r = g3_max_r.max(p[2]);
            g3_max_b = g3_max_b.max(p[0]);
        }
    }
    assert!(
        g3_max_r > 210 && g3_max_b > 210,
        "SweepFan001Deg must render crisp alternating red/blue stripes, got max_r={g3_max_r} max_b={g3_max_b}"
    );

    // G4a. CenteredNonRep135: centered convex wedges keep zero green seams and crisp red/blue split across 135deg.
    let g4a = sc
        .node(snap.find_label("CenteredNonRep135").unwrap().id())
        .unwrap()
        .rect();
    for y in 20u32..180 {
        for x in (20u32..180).step_by(8) {
            let p = px.at((g4a.x as u32) + x, (g4a.y as u32) + y);
            assert!(
                p[1] < 5,
                "CenteredNonRep135 leaked green seam at ({x},{y}): {p:?}"
            );
        }
    }
    let p_g4a_red = px.at((g4a.x as u32) + 170, (g4a.y as u32) + 150);
    let p_g4a_blue = px.at((g4a.x as u32) + 150, (g4a.y as u32) + 170);
    assert!(
        p_g4a_red[2] > 245 && p_g4a_red[0] < 5 && p_g4a_blue[0] > 245 && p_g4a_blue[2] < 5,
        "CenteredNonRep135 must preserve exact red/blue split across 135deg: red={p_g4a_red:?} blue={p_g4a_blue:?}"
    );

    // G4b. MultiTileNonRep135: multi-tile off-center 135deg ray has smooth red -> purple -> blue ramp, zero octant jump.
    let g4b = sc
        .node(snap.find_label("MultiTileNonRep135").unwrap().id())
        .unwrap()
        .rect();
    let p_g4b_a = px.at((g4b.x as u32) + 88, (g4b.y as u32) + 62);
    let p_g4b_m = px.at((g4b.x as u32) + 75, (g4b.y as u32) + 75);
    let p_g4b_b = px.at((g4b.x as u32) + 62, (g4b.y as u32) + 88);
    assert!(
        p_g4b_a[2] > 240
            && p_g4b_a[0] < 10
            && (90..=165).contains(&p_g4b_m[2])
            && (90..=165).contains(&p_g4b_m[0])
            && p_g4b_b[0] > 240
            && p_g4b_b[2] < 10,
        "MultiTileNonRep135 must cross 135deg smoothly without octant jump: a={p_g4b_a:?} m={p_g4b_m:?} b={p_g4b_b:?}"
    );

    // 5. DenseSpaceSolid & DenseSpaceGrad: coverage-weighted collapse (~98.5% = 251 red / 126 purple), NOT SrcOver-depleted ~163 / ~81!
    let g5s = sc
        .node(snap.find_label("DenseSpaceSolid").unwrap().id())
        .unwrap()
        .rect();
    let p_g5s = px.at((g5s.x as u32) + 10, (g5s.y as u32) + 10);
    assert!(
        p_g5s[2].abs_diff(251) <= 6 && p_g5s[0] < 5 && p_g5s[1] < 5,
        "DenseSpaceSolid must preserve exact area coverage (~251 red, no SrcOver alpha loss), got {p_g5s:?}"
    );
    let g5g = sc
        .node(snap.find_label("DenseSpaceGrad").unwrap().id())
        .unwrap()
        .rect();
    let p_g5g = px.at((g5g.x as u32) + 10, (g5g.y as u32) + 10);
    assert!(
        p_g5g[2].abs_diff(126) <= 8 && p_g5g[0].abs_diff(126) <= 8 && p_g5g[1] < 5,
        "DenseSpaceGrad must preserve exact area coverage (~126 red/blue, no SrcOver alpha loss), got {p_g5g:?}"
    );

    // 6. FarEllipticalWings: center (x=200, y=92) is sub-Nyquist averaged purple while left wing (x=5..60, y=52)
    //     preserves crisp high-contrast alternating red & blue stripes (NOT collapsed to flat purple!).
    let g6 = sc
        .node(snap.find_label("FarEllipticalWings").unwrap().id())
        .unwrap()
        .rect();
    let p_g6_mid = px.at((g6.x as u32) + 200, (g6.y as u32) + 92);
    let mut g6_wing_r = 0u8;
    let mut g6_wing_b = 0u8;
    for x in 4u32..60 {
        let p = px.at((g6.x as u32) + x, (g6.y as u32) + 52);
        g6_wing_r = g6_wing_r.max(p[2]);
        g6_wing_b = g6_wing_b.max(p[0]);
    }
    assert!(
        (100..=155).contains(&p_g6_mid[2])
            && (100..=155).contains(&p_g6_mid[0])
            && g6_wing_r > 200
            && g6_wing_b > 200,
        "FarEllipticalWings must keep sub-Nyquist purple center ({p_g6_mid:?}) AND crisp red/blue wing stripes (max_r={g6_wing_r} max_b={g6_wing_b})"
    );

    // Scene 2: text-decoration-thickness 0px vs 0.5px vs 1px, and ::selection text-shadow & text-decoration.
    #[component]
    fn PlaceholderOpacityTextScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 360px; height: 220px; background-color: #ffffff; display: flex; flex-direction: column; gap: 18px; padding: 12px">
                <view style="display: flex; flex-direction: row; gap: 20px; background-color: #ffffff">
                    <text
                        aria:label="Dec0Px"
                        class="underline decoration-0"
                        style="font-size: 16px; color: #000000; text-decoration-color: #ff0000; text-underline-offset: 8px"
                    >
                        "AAAA"
                    </text>
                    <text
                        aria:label="DecHalfPx"
                        style="font-size: 16px; color: #000000; text-decoration-line: underline; text-decoration-color: #ff0000; text-decoration-thickness: 0.5px; text-underline-offset: 8px"
                    >
                        "AAAA"
                    </text>
                    <text
                        aria:label="DecOnePx"
                        style="font-size: 16px; color: #000000; text-decoration-line: underline; text-decoration-color: #ff0000; text-decoration-thickness: 1px; text-underline-offset: 8px"
                    >
                        "AAAA"
                    </text>
                </view>
                <text-input
                    aria:label="SelShadowDec"
                    value="AAAA"
                    class="selection:bg-[#ffffff] selection:text-[#000000] selection:underline selection:decoration-[#0000ff] selection:decoration-2 selection:underline-offset-[4px] selection:text-shadow-[0px_14px_0px_#ff0000]"
                    style="width: 140px; height: 48px; font-size: 18px; background-color: #ffffff; color: #000000"
                />
            </view>
        }
    }

    let mut app2 = Runtime::new();
    app2.mount(|| view! { <PlaceholderOpacityTextScene /> })
        .expect("mount c19 text");
    app2.focus("SelShadowDec").expect("focus SelShadowDec");
    let sel_id = app2
        .presentation()
        .expect("pre-snap")
        .find_label("SelShadowDec")
        .unwrap()
        .id();
    app2.select_all_node(sel_id).expect("select all");
    let snap2 = app2.presentation().expect("c19 text snap");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache2 = SceneCache::with_text_assets(assets).expect("cache2");
    let sc2 = Scene::build_cached(
        &snap2,
        Viewport::new(360.0, 220.0, 1.0).expect("vp c19 text"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache2,
    )
    .expect("sc2");
    let px2 = render(&context, &sc2, format, 360, 220);

    // 7. `text-decoration-thickness: 0px` paints zero red underline pixels; `0.5px` is strictly lighter than `1px`.
    let d0 = sc2.node(snap2.find_label("Dec0Px").unwrap().id()).unwrap();
    let d_half = sc2
        .node(snap2.find_label("DecHalfPx").unwrap().id())
        .unwrap();
    let d_one = sc2
        .node(snap2.find_label("DecOnePx").unwrap().id())
        .unwrap();
    let base_y = d_one.text()[0].baseline();
    let ul_y = (base_y + 8.0).floor() as u32;
    let min_green_in_band = |r: zenui_render::Rect| -> u8 {
        let mut mg = 255u8;
        for y in ul_y..=(ul_y + 2) {
            for x in ((r.x as u32) + 2)..((r.right() as u32).saturating_sub(2)) {
                mg = mg.min(px2.at(x, y)[1]);
            }
        }
        mg
    };
    let g_zero = min_green_in_band(d0.rect());
    let g_half = min_green_in_band(d_half.rect());
    let g_one = min_green_in_band(d_one.rect());
    assert!(
        g_zero > 250 && (60..=210).contains(&g_half) && g_one < 30 && g_half > g_one + 40,
        "text-decoration-thickness must paint 0px=white (g={g_zero}), 0.5px=antialiased pink (g={g_half}), 1px=solid red (g={g_one})"
    );

    // 8. `::selection` paints blue underline at baseline+4 AND red text-shadow at baseline+14!
    let sel_el = sc2.node(sel_id).unwrap();
    let sel_r = sel_el.rect();
    let sel_base = sel_el.text()[0].baseline();
    let mut found_sel_blue_ul = false;
    for y in ((sel_base + 3.0) as u32)..=((sel_base + 7.0) as u32) {
        for x in ((sel_r.x as u32) + 4)..((sel_r.right() as u32).saturating_sub(4)) {
            let p = px2.at(x, y);
            if p[0] > 200 && p[2] < 40 && p[1] < 40 {
                found_sel_blue_ul = true;
            }
        }
    }
    let mut found_sel_red_shadow = false;
    for y in ((sel_base + 8.0) as u32)..=((sel_base + 18.0) as u32) {
        for x in ((sel_r.x as u32) + 2)..((sel_r.right() as u32).saturating_sub(2)) {
            let p = px2.at(x, y);
            if p[2] > 180 && p[0] < 60 && p[1] < 60 {
                found_sel_red_shadow = true;
            }
        }
    }
    assert!(
        found_sel_blue_ul && found_sel_red_shadow,
        "::selection must paint blue underline (found={found_sel_blue_ul}) AND red offset text-shadow (found={found_sel_red_shadow})"
    );
}

#[test]
fn s03_conic_unroll_radial_rings_and_current_color_regressions() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn ConicUnrollAndRadialRingsScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 560px; height: 420px; background-color: #000000; display: flex; flex-direction: column; gap: 8px; padding: 8px">
                <view style="position: relative; display: flex; flex-direction: row; gap: 8px; align-items: center">
                    <view
                        aria:label="SmoothRamp200k"
                        style="width: 140px; height: 24px; background-image: linear-gradient(90deg, #ff0000 0px, #0000ff 100px, #0000ff 200000px); background-size: 200000px 24px; background-position: 20px 0px; background-repeat: repeat"
                    />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view style="position: absolute; left: 0px; top: 0px; width: 200px; height: 200px; transform: scaleX(0); background-size: 2px 2px; background-repeat: repeat; background-image: conic-gradient(#ff0000, #0000ff)" />
                    <view
                        aria:label="VisibleAfterSingular"
                        style="width: 140px; height: 24px; background-image: linear-gradient(90deg, #ff0000 0, #0000ff 100px, #0000ff 100%); background-size: 2000000px 24px; background-position: 20px 0px; background-repeat: repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 12px; align-items: flex-start">
                    <view
                        aria:label="RepRadial2M"
                        style="width: 160px; height: 160px; background-image: repeating-radial-gradient(circle at 50% 50%, #ff0000 0px, #0000ff 60px, #0000ff 2000000px); background-repeat: no-repeat"
                    />
                    <view
                        aria:label="RepConic100k"
                        style="width: 120px; height: 120px; background-image: repeating-conic-gradient(from 0deg at 50% 50%, #ff0000 0deg, #0000ff 30deg, #0000ff 100000deg); background-repeat: no-repeat"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 12px; align-items: flex-start; background-color: #ffffff; padding: 8px">
                    <text-input
                        aria:label="TextDecCurrentColorDark"
                        value="AAAA"
                        class="selection:text-[#ffff00] selection:bg-[#000000]"
                        style="width: 120px; height: 42px; font-size: 18px; background-color: #000000; color: #00ff00; text-decoration: underline; text-underline-offset: 6px; text-decoration-thickness: 3px"
                    />
                    <text-input
                        aria:label="SelOverrideFromZeroThick"
                        value="AAAA"
                        class="underline decoration-0 selection:bg-[#ffffff] selection:text-[#000000] selection:decoration-4 selection:decoration-[#0000ff] selection:underline-offset-[10px]"
                        style="width: 120px; height: 48px; font-size: 18px; background-color: #ffffff; color: #000000"
                    />
                    <text-input
                        aria:label="SelOverlapLineHeight"
                        multiline={true}
                        value="AAAA\nBBBB"
                        class="selection:text-[#0000ff] selection:bg-[#ffffff]"
                        style="width: 120px; height: 64px; padding: 8px; border: none; font-size: 20px; line-height: 0.6; background-color: #ffffff; color: #ff0000"
                    />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <ConicUnrollAndRadialRingsScene /> })
        .expect("mount conic unroll");
    let pre = app.presentation().expect("pre conic unroll");
    let dark_id = pre.find_label("TextDecCurrentColorDark").unwrap().id();
    let zero_id = pre.find_label("SelOverrideFromZeroThick").unwrap().id();
    let overlap_id = pre.find_label("SelOverlapLineHeight").unwrap().id();
    app.select_all_node(dark_id).expect("select dark");
    app.select_all_node(zero_id).expect("select zero");
    app.select_all_node(overlap_id).expect("select overlap");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache conic unroll");
    let mut build_focused = |target: NodeId| {
        app.focus_node(target).expect("focus conic unroll input");
        let snap = app.presentation().expect("conic unroll snap");
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(560.0, 420.0, 1.0).expect("vp conic unroll"),
            &test_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc conic unroll");
        let px = render(&context, &sc, format, 560, 420);
        (snap, sc, px)
    };
    let (snap, sc, px) = build_focused(dark_id);

    // 1. SmoothRamp200k: multi-tile (`background-position: 20px 0; repeat`) forces `AdaptivePlan::LinearBands`:
    //    Tile -1 `[0, 20]` is pure blue, Tile 0 `[20, 120]` is a true smooth ramp at x=45, 70, 95 (zero 2-texel banding).
    let r1 = sc
        .node(snap.find_label("SmoothRamp200k").unwrap().id())
        .unwrap()
        .rect();
    let p10 = px.at((r1.x + 10.0) as u32, (r1.y + 12.0) as u32);
    let p45 = px.at((r1.x + 45.0) as u32, (r1.y + 12.0) as u32);
    let p70 = px.at((r1.x + 70.0) as u32, (r1.y + 12.0) as u32);
    let p95 = px.at((r1.x + 95.0) as u32, (r1.y + 12.0) as u32);
    assert!(
        p10[0] > 245
            && p10[2] < 10
            && (178..=204).contains(&p45[2])
            && (50..=78).contains(&p45[0])
            && (114..=142).contains(&p70[2])
            && (114..=142).contains(&p70[0])
            && (50..=78).contains(&p95[2])
            && (178..=204).contains(&p95[0]),
        "SmoothRamp200k must render Tile-1 blue + smooth Tile-0 ramp via LinearBands: p10={p10:?} p45={p45:?} p70={p70:?} p95={p95:?}"
    );

    // 2. VisibleAfterSingular: 7 preceding `scaleX(0)` siblings (unguarded 70,000 > MAX_FRAME_BG_TILES=65,536)
    //    drain 0 tile_budget so multi-tile `VisibleAfterSingular` keeps Tile -1 blue AND Tile 0 purple midpoint.
    let r2 = sc
        .node(snap.find_label("VisibleAfterSingular").unwrap().id())
        .unwrap()
        .rect();
    let p_vis_t0 = px.at((r2.x + 10.0) as u32, (r2.y + 12.0) as u32);
    let p_vis_mid = px.at((r2.x + 70.0) as u32, (r2.y + 12.0) as u32);
    assert!(
        p_vis_t0[0] > 245
            && p_vis_t0[2] < 10
            && (110..=146).contains(&p_vis_mid[2])
            && (110..=146).contains(&p_vis_mid[0]),
        "VisibleAfterSingular must not lose tile_budget to scaleX(0) siblings: t0={p_vis_t0:?} mid={p_vis_mid:?}"
    );

    // 3. RepRadial2M & RepConic100k: single-period clamped radial & unrolled conic preserve smooth ramps!
    let rr = sc
        .node(snap.find_label("RepRadial2M").unwrap().id())
        .unwrap()
        .rect();
    let rr_c = px.at((rr.x + 80.0) as u32, (rr.y + 80.0) as u32);
    let rr_m = px.at((rr.x + 110.0) as u32, (rr.y + 80.0) as u32);
    let rr_o = px.at((rr.x + 150.0) as u32, (rr.y + 80.0) as u32);
    assert!(
        rr_c[2] > 245
            && rr_c[0] < 10
            && (110..=145).contains(&rr_m[2])
            && (110..=145).contains(&rr_m[0])
            && rr_o[0] > 245
            && rr_o[2] < 10,
        "RepRadial2M must render red center, purple r=30, blue r=70: c={rr_c:?} m={rr_m:?} o={rr_o:?}"
    );

    let rc = sc
        .node(snap.find_label("RepConic100k").unwrap().id())
        .unwrap()
        .rect();
    let rc_15 = px.at((rc.x + 70.0) as u32, (rc.y + 21.0) as u32);
    let rc_90 = px.at((rc.x + 100.0) as u32, (rc.y + 60.0) as u32);
    assert!(
        (100..=155).contains(&rc_15[2])
            && (100..=155).contains(&rc_15[0])
            && rc_90[0] > 245
            && rc_90[2] < 10,
        "RepConic100k must render purple 15deg ray & pure blue 90deg ray: 15={rc_15:?} 90={rc_90:?}"
    );

    // 4. TextDecCurrentColorDark: selected shorthand `text-decoration: underline` renders yellow (NOT black!).
    let d_el = sc.node(dark_id).unwrap();
    let d_r = d_el.rect();
    let d_base = d_el.text()[0].baseline();
    let mut found_yellow_ul = false;
    for y in ((d_base + 5.0) as u32)..=((d_base + 11.0) as u32) {
        for x in ((d_r.x as u32) + 4)..((d_r.right() as u32).saturating_sub(4)) {
            let p = px.at(x, y);
            if p[2] > 200 && p[1] > 200 && p[0] < 40 {
                found_yellow_ul = true;
            }
        }
    }
    assert!(
        found_yellow_ul,
        "TextDecCurrentColorDark must paint yellow ::selection underline via dynamic currentColor"
    );

    // 5. SelOverrideFromZeroThick: base `decoration-0` + `::selection` thickness 4px offset 10px paints blue underline
    //    AND expands `paint_bounds` to cover it.
    let (_z_snap, z_sc, z_px) = build_focused(zero_id);
    let z_el = z_sc.node(zero_id).unwrap();
    let z_r = z_el.rect();
    let z_base = z_el.text()[0].baseline();
    assert!(
        z_el.paint_bounds().bottom() >= z_base + 13.0,
        "SelOverrideFromZeroThick paint_bounds must cover offset=10px thickness=4px underline (pb={:?} base={z_base})",
        z_el.paint_bounds()
    );
    let mut found_blue_ul = false;
    for y in ((z_base + 9.0) as u32)..=((z_base + 16.0) as u32) {
        for x in ((z_r.x as u32) + 4)..((z_r.right() as u32).saturating_sub(4)) {
            let p = z_px.at(x, y);
            if p[0] > 200 && p[2] < 40 && p[1] < 40 {
                found_blue_ul = true;
            }
        }
    }
    assert!(
        found_blue_ul,
        "SelOverrideFromZeroThick must paint blue ::selection underline at baseline+10..14"
    );

    // 6. SelOverlapLineHeight: multiline `line-height: 0.6` fully selected must have overlapping selection rects,
    //    paint blue glyphs inside the overlap band, and have ZERO red glyph leak across the selected union!
    let (_o_snap, o_sc, o_px) = build_focused(overlap_id);
    let o_el = o_sc.node(overlap_id).unwrap();
    let o_r = o_el.rect();
    let o_sel_rects: Vec<zenui_render::Rect> = o_sc
        .decorations()
        .iter()
        .filter(|d| d.node() == overlap_id && d.kind() == zenui_render::DecorationKind::Selection)
        .map(|d| d.rect())
        .collect();
    assert!(
        o_sel_rects.len() == 2 && o_sel_rects[0].bottom() > o_sel_rects[1].y + 1.0,
        "SelOverlapLineHeight must produce 2 overlapping selection rects, got {o_sel_rects:?}"
    );
    let overlap_y0 = (o_sel_rects[1].y.ceil() as u32).max(o_r.y as u32);
    let overlap_y1 = (o_sel_rects[0].bottom().floor() as u32).min(o_r.bottom() as u32);
    let mut found_blue_in_overlap = false;
    for r in &o_sel_rects {
        let rx0 = (r.x.ceil() as u32).max(o_r.x as u32);
        let rx1 = (r.right().floor() as u32).min(o_r.right() as u32);
        let ry0 = (r.y.ceil() as u32).max(o_r.y as u32);
        let ry1 = (r.bottom().floor() as u32).min(o_r.bottom() as u32);
        for y in ry0..ry1 {
            for x in rx0..rx1 {
                let p = o_px.at(x, y);
                if y >= overlap_y0 && y < overlap_y1 && p[0] > 180 && p[2] < 80 && p[1] < 80 {
                    found_blue_in_overlap = true;
                }
                assert!(
                    !(p[2] > 160 && p[0] < 100 && p[1] < 100),
                    "SelOverlapLineHeight leaked unselected red glyph inside selection {r:?} (all={o_sel_rects:?} box={o_r:?}) at ({x},{y}): {p:?}"
                );
            }
        }
    }
    assert!(
        found_blue_in_overlap,
        "SelOverlapLineHeight must paint blue selected glyphs inside overlapping band y={overlap_y0}..{overlap_y1} (sel={o_sel_rects:?})"
    );
}

#[test]
fn s03_balanced_lut_split_packed_radial_rings_and_composite_current_color_regressions() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn PackedRingsAndCompositeCcScene() -> MountResult<MountPlan> {
        css! {
            .ph-mix-cc::placeholder {
                color: #ff0000;
            }
            .sel-mix-cc::selection {
                color: #ff0000;
                background-color: #000000;
            }
        }
        view! {
            <view style="width: 660px; height: 480px; background-color: #000000; display: flex; flex-direction: column; gap: 10px; padding: 10px">
                <view style="display: flex; flex-direction: row; gap: 10px; align-items: flex-start">
                    <view
                        aria:label="ProjLin200k"
                        style="width: 180px; height: 80px; background-size: 3000px 0.2px; background-repeat: repeat; background-image: repeating-linear-gradient(60deg, #ff0000 0px, #ff0000 100px, #0000ff 100px, #0000ff 3000px)"
                    />
                    <view
                        aria:label="FarRadialK1Curved"
                        style="width: 80px; height: 220px; background-repeat: no-repeat; background-image: repeating-radial-gradient(circle 1000px at -1000px 110px, #ff0000 0px, #ff0000 40px, #0000ff 40px, #0000ff 1000px)"
                    />
                    <view
                        aria:label="RepConicWrap0Deg"
                        style="width: 200px; height: 200px; background-repeat: no-repeat; background-image: repeating-conic-gradient(from 0deg at 40% 300%, #ff0000 0deg, #0000ff 90deg, #00ff00 180deg)"
                    />
                    <view
                        aria:label="RadRings20Packed"
                        style="width: 100px; height: 100px; background-repeat: no-repeat; background-image: radial-gradient(circle 10000px at 50% 50%, #ff0000 0px, #ff0000 2px, #0000ff 2px, #0000ff 4px, #ff0000 4px, #ff0000 6px, #0000ff 6px, #0000ff 8px, #ff0000 8px, #ff0000 10px, #0000ff 10px, #0000ff 12px, #ff0000 12px, #ff0000 14px, #0000ff 14px, #0000ff 16px, #ff0000 16px, #ff0000 18px, #0000ff 18px, #0000ff 20px, #ff0000 20px, #ff0000 22px, #0000ff 22px, #0000ff 24px, #ff0000 24px, #ff0000 26px, #0000ff 26px, #0000ff 28px, #ff0000 28px, #ff0000 30px, #0000ff 30px, #0000ff 32px, #ff0000 32px, #ff0000 34px, #0000ff 34px, #0000ff 36px, #ff0000 36px, #ff0000 38px, #0000ff 38px, #0000ff 40px, #0000ff 10000px)"
                    />
                </view>
                <view style="display: flex; flex-direction: row; gap: 14px; align-items: flex-start">
                    <view
                        aria:label="ScaledConicWrap"
                        style="width: 200px; height: 200px; overflow: hidden; background-color: #000000"
                    >
                        <view
                            style="width: 10px; height: 10px; transform: scale(20); transform-origin: 0px 0px; background-repeat: no-repeat; background-image: conic-gradient(from 0deg at 50% 50%, #ff0000 0deg, #ff0000 44deg, #0000ff 46deg, #0000ff 360deg)"
                        />
                    </view>
                    <view style="display: flex; flex-direction: column; gap: 12px">
                        <text-input
                            aria:label="CompositeCcPlaceholder"
                            value=""
                            placeholder="AAAA"
                            class="ph-mix-cc"
                            style="width: 140px; height: 42px; font-size: 18px; background-color: #000000; color: #0000ff; text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 50%, #ffffff); text-underline-offset: 6px; text-decoration-thickness: 3px"
                        />
                        <text-input
                            aria:label="CompositeCcSelection"
                            value="AAAA"
                            class="sel-mix-cc"
                            style="width: 140px; height: 42px; font-size: 18px; background-color: #000000; color: #0000ff; text-decoration: underline; text-decoration-color: color-mix(in srgb, currentColor 50%, #ffffff); text-underline-offset: 6px; text-decoration-thickness: 3px"
                        />
                    </view>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <PackedRingsAndCompositeCcScene /> })
        .expect("mount packed rings");
    let pre = app.presentation().expect("pre packed rings");
    let ph_id = pre.find_label("CompositeCcPlaceholder").unwrap().id();
    let sel_id = pre.find_label("CompositeCcSelection").unwrap().id();
    app.select_all_node(sel_id).expect("select packed rings");
    app.focus_node(sel_id).expect("focus packed rings");
    let snap = app.presentation().expect("packed rings snap");
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache packed rings");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(660.0, 480.0, 1.0).expect("vp packed rings"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc packed rings");
    let px = render(&context, &sc, format, 660, 480);

    // 1. ProjLin200k: repeating 60deg on `primary_tile` 3000x0.2px places 100px hard stop at x=115.4px
    //     so x=100 is pure red & x=130 is pure blue (broken cull_rect shifted hard stop to x=92.4px -> blue at x=100!).
    let g1 = sc
        .node(snap.find_label("ProjLin200k").unwrap().id())
        .unwrap()
        .rect();
    let g1_red = px.at((g1.x + 100.0) as u32, (g1.y + 40.0) as u32);
    let g1_blue = px.at((g1.x + 130.0) as u32, (g1.y + 40.0) as u32);
    assert!(
        g1_red[2] > 240 && g1_red[0] < 15 && g1_blue[0] > 240 && g1_blue[2] < 15,
        "ProjLin200k must use primary_tile geometry (hard stop at x=115.4px, not cull_rect-shifted 92.4px): red100={g1_red:?} blue130={g1_blue:?}"
    );

    // 2. FarRadialK1Curved: midline (38, 110) has r=1038 (< 1040 -> red) while top (38, 5) has r=1043.3 (> 1040 -> blue).
    let g2 = sc
        .node(snap.find_label("FarRadialK1Curved").unwrap().id())
        .unwrap()
        .rect();
    let g2_mid = px.at((g2.x + 38.0) as u32, (g2.y + 110.0) as u32);
    let g2_top = px.at((g2.x + 38.0) as u32, (g2.y + 5.0) as u32);
    assert!(
        g2_mid[2] > 240 && g2_mid[0] < 15 && g2_top[0] > 240 && g2_top[2] < 15,
        "FarRadialK1Curved must curve hard stop at k0=1 (mid red, top blue): mid={g2_mid:?} top={g2_top:?}"
    );

    // 3. RepConicWrap0Deg: integer-cycle repeating conic straddling 0deg ray (x=80) paints green left & red right!
    let g3 = sc
        .node(snap.find_label("RepConicWrap0Deg").unwrap().id())
        .unwrap()
        .rect();
    let g3_left = px.at((g3.x + 70.0) as u32, (g3.y + 50.0) as u32);
    let g3_right = px.at((g3.x + 90.0) as u32, (g3.y + 50.0) as u32);
    assert!(
        g3_left[1] > 235 && g3_left[2] < 20 && g3_right[2] > 235 && g3_right[1] < 20,
        "RepConicWrap0Deg must unwrap across 0deg ray (left green, right red): left={g3_left:?} right={g3_right:?}"
    );

    // 4. RadRings20Packed: 20 alternating 2px bands in 0..0.4% keep crisp red/blue at bands 0, 1, 18, 19.
    let g4 = sc
        .node(snap.find_label("RadRings20Packed").unwrap().id())
        .unwrap()
        .rect();
    let g4_b0 = px.at((g4.x + 51.0) as u32, (g4.y + 50.0) as u32);
    let g4_b1 = px.at((g4.x + 53.0) as u32, (g4.y + 50.0) as u32);
    let g4_b18 = px.at((g4.x + 87.0) as u32, (g4.y + 50.0) as u32);
    let g4_b19 = px.at((g4.x + 89.0) as u32, (g4.y + 50.0) as u32);
    assert!(
        g4_b0[2] > 235
            && g4_b0[0] < 20
            && g4_b1[0] > 235
            && g4_b1[2] < 20
            && g4_b18[2] > 235
            && g4_b18[0] < 20
            && g4_b19[0] > 235
            && g4_b19[2] < 20,
        "RadRings20Packed must resolve all 20 clustered rings without depth-16 fallback: b0={g4_b0:?} b1={g4_b1:?} b18={g4_b18:?} b19={g4_b19:?}"
    );

    // 5. ScaledConicWrap: `scale(20)` 10x10 conic keeps sharp red (< 44deg), purple (exact 45deg at pixel center (160.5, 39.5)), blue (> 46deg).
    let g5 = sc
        .node(snap.find_label("ScaledConicWrap").unwrap().id())
        .unwrap()
        .rect();
    let g5_r = px.at((g5.x + 145.0) as u32, (g5.y + 30.0) as u32);
    let g5_m = px.at((g5.x + 160.0) as u32, (g5.y + 39.0) as u32);
    let g5_b = px.at((g5.x + 170.0) as u32, (g5.y + 55.0) as u32);
    assert!(
        g5_r[2] > 240
            && g5_r[0] < 15
            && (90..=165).contains(&g5_m[2])
            && (90..=165).contains(&g5_m[0])
            && g5_b[0] > 240
            && g5_b[2] < 15,
        "ScaledConicWrap under scale(20) must preserve exact 44..46deg ramp: r={g5_r:?} m={g5_m:?} b={g5_b:?}"
    );

    // 6. Composite `color-mix(in srgb, currentColor 50%, #ffffff)` on both `::placeholder` and `::selection`
    //     re-evaluates against red pseudo foreground -> pink `[128, 128, 255, 255]` (BGRA), NOT light-blue `[255, 128, 128, 255]`!
    for (id, label) in [
        (ph_id, "CompositeCcPlaceholder"),
        (sel_id, "CompositeCcSelection"),
    ] {
        let el = sc.node(id).unwrap();
        let r = el.rect();
        let base = el.text()[0].baseline();
        let mut found_pink = false;
        let mut found_light_blue = false;
        for y in ((base + 5.0) as u32)..=((base + 11.0) as u32) {
            for x in ((r.x as u32) + 4)..((r.right() as u32).saturating_sub(4)) {
                let p = px.at(x, y);
                if p[2] > 230 && (105..=150).contains(&p[1]) && (105..=150).contains(&p[0]) {
                    found_pink = true;
                }
                if p[0] > 230 && (105..=150).contains(&p[1]) && (105..=150).contains(&p[2]) {
                    found_light_blue = true;
                }
            }
        }
        assert!(
            found_pink && !found_light_blue,
            "{label} must re-evaluate composite color-mix(currentColor) to pink underline (found_pink={found_pink}, found_light_blue={found_light_blue})"
        );
    }
}

#[test]
fn s03_anisotropic_ring_collapse_dark_current_color_and_from_font_regressions() {
    use zenui::style::theme::Theme;

    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    // Scene 1: Light canvas testing multi-run cutout, vertical clip + large offset,
    // tight line-height partial vertical clip, horizontal clip dashed phase, and from-font vs auto thickness.
    #[component]
    fn AnisotropicRingLightScene() -> MountResult<MountPlan> {
        css! {
            .sel-blue::selection {
                text-decoration-color: #0000ff;
                background-color: #ffffff;
                color: #000000;
            }
            .sel-red::selection {
                color: #ff0000;
                text-decoration-color: #ff0000;
                background-color: #ffffff;
            }
            .sel-dash::selection {
                color: #000000;
                text-decoration-line: underline;
                text-decoration-style: dashed;
                text-decoration-color: #ff0000;
                text-decoration-thickness: 2px;
                text-underline-offset: 6px;
                background-color: #ffffff;
            }
        }
        view! {
            <view style="width: 560px; height: 420px; background-color: #ffffff; display: flex; flex-direction: column; gap: 12px; padding: 10px">
                <view style="display: flex; flex-direction: row; gap: 12px; align-items: flex-start">
                    <text-input
                        aria:label="MultiRunCutout"
                        value="AA \u{05D0}\u{05D1}"
                        class="sel-blue"
                        style="width: 160px; height: 40px; border: none; padding: 4px; font-size: 16px; background-color: #ffffff; color: #000000; text-decoration: underline; text-decoration-color: #ff0000; text-decoration-thickness: 3px; text-underline-offset: 4px"
                    />
                    <view aria:label="ClipLargeOffset" style="width: 140px; height: 40px; overflow: hidden; background-color: #ffffff">
                        <text-input
                            aria:label="LargeOffsetInput"
                            value="AAAA"
                            class="sel-red"
                            style="margin-top: -22px; width: 140px; height: 60px; padding: 0px; border: none; font-size: 16px; background-color: #ffffff; color: #000000; text-decoration: underline; text-underline-offset: 20px; text-decoration-thickness: 3px; text-decoration-color: #0000ff"
                        />
                    </view>
                    <view aria:label="ClipTightLH" style="width: 140px; height: 44px; overflow: hidden; background-color: #ffffff">
                        <text-input
                            aria:label="TightLHInput"
                            multiline={true}
                            value="AA\nBBBBBB"
                            class="sel-red"
                            style="margin-top: -18px; width: 140px; height: 80px; padding: 0px; border: none; font-size: 20px; line-height: 0.5; background-color: #ffffff; color: #000000; text-decoration: underline; text-decoration-thickness: 3px; text-underline-offset: 6px; text-decoration-color: #0000ff"
                        />
                    </view>
                </view>
                <view style="display: flex; flex-direction: row; gap: 12px; align-items: flex-start">
                    <view aria:label="DashRefBox" style="width: 120px; height: 40px; overflow: hidden; background-color: #ffffff">
                        <text-input
                            aria:label="DashRefInput"
                            value="AAAAAAAAAAAA"
                            class="sel-dash"
                            style="margin-left: 0px; width: 220px; height: 40px; padding: 0px; border: none; font-size: 16px; background-color: #ffffff; color: #000000"
                        />
                    </view>
                    <view aria:label="DashShiftBox" style="width: 120px; height: 40px; overflow: hidden; background-color: #ffffff">
                        <text-input
                            aria:label="DashShiftInput"
                            value="AAAAAAAAAAAA"
                            class="sel-dash"
                            style="margin-left: -13px; width: 220px; height: 40px; padding: 0px; border: none; font-size: 16px; background-color: #ffffff; color: #000000"
                        />
                    </view>
                </view>
                <view style="display: flex; flex-direction: row; gap: 20px; align-items: flex-start">
                    <text
                        aria:label="ThickAuto"
                        style="font-size: 36px; color: #000000; text-decoration-line: underline; text-decoration-color: #ff0000; text-decoration-thickness: auto; text-underline-offset: 10px"
                    >
                        "AAAA"
                    </text>
                    <text
                        aria:label="ThickFromFont"
                        style="font-size: 36px; color: #000000; text-decoration-line: underline; text-decoration-color: #ff0000; text-decoration-thickness: from-font; text-underline-offset: 10px"
                    >
                        "AAAA"
                    </text>
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <AnisotropicRingLightScene /> })
        .expect("mount aniso light");
    let pre = app.presentation().expect("pre aniso light");
    let mr_id = pre.find_label("MultiRunCutout").unwrap().id();
    let lo_id = pre.find_label("LargeOffsetInput").unwrap().id();
    let tlh_id = pre.find_label("TightLHInput").unwrap().id();
    let dr_id = pre.find_label("DashRefInput").unwrap().id();
    let ds_id = pre.find_label("DashShiftInput").unwrap().id();
    app.select_all_node(mr_id).expect("sel mr");
    app.select_all_node(lo_id).expect("sel lo");
    app.set_selection_node(tlh_id, 0, 2)
        .expect("sel line0 only");
    app.select_all_node(dr_id).expect("sel dr");
    app.select_all_node(ds_id).expect("sel ds");

    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache aniso light");
    let mut build_focused = |target: NodeId| {
        app.focus_node(target).expect("focus aniso light input");
        let snap = app.presentation().expect("snap aniso light");
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(560.0, 420.0, 1.0).expect("vp aniso light"),
            &test_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc aniso light");
        let px = render(&context, &sc, format, 560, 420);
        (snap, sc, px)
    };
    let (snap, sc, px) = build_focused(mr_id);

    // 1. MultiRunCutout: bidi line produces >= 2 runs on the same baseline; `::selection { text-decoration-color: rgb(0, 0, 255) }`
    //    cuts out the entire base red underline with zero red bleed and repaints a clean blue underline.
    let mr_el = sc.node(mr_id).unwrap();
    assert!(
        mr_el.text().len() >= 2,
        "MultiRunCutout must shape into >= 2 TextRuns on one visual line, got {}",
        mr_el.text().len()
    );
    let mr_r = mr_el.rect();
    let mr_base = mr_el.text()[0].baseline();
    let mut mr_blue = 0_u32;
    for y in ((mr_base + 3.0) as u32)..=((mr_base + 9.0) as u32) {
        for x in ((mr_r.x as u32) + 2)..((mr_r.right() as u32).saturating_sub(2)) {
            let p = px.at(x, y);
            assert!(
                !(p[2] > 160 && p[1] < 100 && p[0] < 100),
                "MultiRunCutout leaked uncut base red underline at ({x},{y}): {p:?}"
            );
            if p[0] > 180 && p[2] < 80 && p[1] < 80 {
                mr_blue += 1;
            }
        }
    }
    assert!(
        mr_blue >= 20,
        "MultiRunCutout must repaint blue selection underline across bidi runs, got {mr_blue}"
    );

    // 2. LargeOffsetInput: line box is above clip y0, underline at baseline+20 is inside clip ->
    //     base blue underline is cut out and `::selection` red underline paints cleanly!
    let (lo_snap, lo_sc, lo_px) = build_focused(lo_id);
    let lo_box = lo_sc
        .node(lo_snap.find_label("ClipLargeOffset").unwrap().id())
        .unwrap()
        .rect();
    let mut found_lo_red = false;
    let mut found_lo_blue = false;
    for y in (lo_box.y as u32)..(lo_box.bottom() as u32) {
        for x in ((lo_box.x as u32) + 2)..((lo_box.right() as u32).saturating_sub(2)) {
            let p = lo_px.at(x, y);
            if p[2] > 200 && p[0] < 40 && p[1] < 40 {
                found_lo_red = true;
            }
            if p[0] > 200 && p[2] < 40 && p[1] < 40 {
                found_lo_blue = true;
            }
        }
    }
    assert!(
        found_lo_red && !found_lo_blue,
        "LargeOffsetInput must paint red ::selection underline and cut out blue base underline even when line box is above clip (red={found_lo_red}, blue={found_lo_blue})"
    );

    // 3. TightLHInput: only line 0 ("AA") is selected; clipped line 0 must NOT misassign to line 1 ("BBBBBB"),
    //     so line 1's underline stays blue (uncut) and has zero red ::selection underline on line 1's baseline!
    let (tlh_snap, tlh_sc, tlh_px) = build_focused(tlh_id);
    let tlh_el = tlh_sc.node(tlh_id).unwrap();
    let tlh_box = tlh_sc
        .node(tlh_snap.find_label("ClipTightLH").unwrap().id())
        .unwrap()
        .rect();
    assert!(tlh_el.text().len() >= 2);
    let line1_ul_y = (tlh_el.text()[1].baseline() + 6.0) as u32;
    let mut found_line1_blue = false;
    let mut found_line1_red = false;
    for y in line1_ul_y..=(line1_ul_y + 3).min((tlh_box.bottom() as u32).saturating_sub(1)) {
        for x in ((tlh_box.x as u32) + 2)..((tlh_box.x as u32) + 30) {
            let p = tlh_px.at(x, y);
            if p[0] > 200 && p[2] < 40 && p[1] < 40 {
                found_line1_blue = true;
            }
            if p[2] > 200 && p[0] < 40 && p[1] < 40 {
                found_line1_red = true;
            }
        }
    }
    assert!(
        found_line1_blue && !found_line1_red,
        "TightLHInput clipped line 0 selection must not misassign onto unselected line 1 (line1_blue={found_line1_blue}, line1_red={found_line1_red})"
    );

    // 4. DashRefBox vs DashShiftBox (`margin-left: -13px`): pixel-exact dash phase match in overlapping region!
    let (dr_snap, dr_sc, dr_px) = build_focused(dr_id);
    let (ds_snap, ds_sc, ds_px) = build_focused(ds_id);
    let dr_box = dr_sc
        .node(dr_snap.find_label("DashRefBox").unwrap().id())
        .unwrap()
        .rect();
    let ds_box = ds_sc
        .node(ds_snap.find_label("DashShiftBox").unwrap().id())
        .unwrap()
        .rect();
    let dr_base = dr_sc.node(dr_id).unwrap().text()[0].baseline();
    let ds_base = ds_sc.node(ds_id).unwrap().text()[0].baseline();
    let dr_y = (dr_base + 7.0) as u32;
    let ds_y = (ds_base + 7.0) as u32;
    let mut red_hits = 0usize;
    let mut white_hits = 0usize;
    for dx in 0u32..80 {
        let p_ref = dr_px.at((dr_box.x as u32) + 13 + dx, dr_y);
        let p_shf = ds_px.at((ds_box.x as u32) + dx, ds_y);
        let ref_is_red = p_ref[2] > 180 && p_ref[0] < 80;
        let shf_is_red = p_shf[2] > 180 && p_shf[0] < 80;
        if ref_is_red {
            red_hits += 1;
        } else {
            white_hits += 1;
        }
        assert_eq!(
            ref_is_red, shf_is_red,
            "dashed ::selection phase drifted at offset dx={dx}: ref={p_ref:?} shifted={p_shf:?}"
        );
    }
    assert!(
        red_hits > 10 && white_hits > 10,
        "dashed ::selection must show alternating dashes and gaps (red={red_hits}, white={white_hits})"
    );

    // 6. ThickFromFont vs ThickAuto on Tuffy at 36px: from-font draws strictly fewer vertical red pixels than auto (2.88px)!
    let ta_el = sc.node(snap.find_label("ThickAuto").unwrap().id()).unwrap();
    let tf_el = sc
        .node(snap.find_label("ThickFromFont").unwrap().id())
        .unwrap();
    let red_col_sum = |el: &zenui_render::SceneElement| -> u32 {
        let r = el.rect();
        let base = el.text()[0].baseline();
        let x = (r.x + r.width * 0.5) as u32;
        let mut sum = 0u32;
        for y in ((base + 8.0) as u32)..=((base + 16.0) as u32) {
            let p = px.at(x, y);
            sum += u32::from(255u8.saturating_sub(p[1]));
        }
        sum
    };
    let auto_cov = red_col_sum(ta_el);
    let ff_cov = red_col_sum(tf_el);
    assert!(
        auto_cov > 600 && ff_cov > 120 && auto_cov > ff_cov + 250,
        "from-font (Tuffy ~0.88px) must render strictly thinner underline than auto (2.88px): auto_cov={auto_cov} ff_cov={ff_cov}"
    );

    // Scene 2: Dark-theme `currentColor` GPU pixels (undeclared `color` on `Theme::dark()`, black canvas).
    #[component]
    fn DarkCurrentColorScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 220px; height: 120px; background-color: #000000; padding: 12px">
                <text
                    aria:label="DarkBox"
                    style="width: 180px; height: 80px; padding: 8px; font-size: 18px; border: 3px solid currentColor; text-shadow: 0px 24px 0px currentColor; text-decoration: underline; text-decoration-thickness: 3px; text-underline-offset: 6px; text-decoration-color: color-mix(in srgb, currentColor 50%, #ff0000)"
                >
                    "AAAA"
                </text>
            </view>
        }
    }

    let mut dark_app = Runtime::new();
    dark_app
        .mount(|| view! { <DarkCurrentColorScene /> })
        .expect("mount dark cc");
    let dark_snap = dark_app.presentation().expect("snap dark cc");
    let dark_env = test_env().with_theme(Theme::dark());
    let dark_sc = Scene::build_cached(
        &dark_snap,
        Viewport::new(220.0, 120.0, 1.0).expect("vp dark cc"),
        &dark_env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc dark cc");
    let dark_px = render(&context, &dark_sc, format, 220, 120);

    let db_el = dark_sc
        .node(dark_snap.find_label("DarkBox").unwrap().id())
        .unwrap();
    let db_r = db_el.rect();
    // Top border (y = db_r.y + 1) must be bright near-white (~250), NOT black!
    let p_border = dark_px.at((db_r.x + 60.0) as u32, (db_r.y + 1.0) as u32);
    assert!(
        p_border[0] > 230 && p_border[1] > 230 && p_border[2] > 230,
        "dark-theme border-color: currentColor must render bright foreground, got {p_border:?}"
    );
    // Underline (`color-mix(in srgb, currentColor 50%, #ff0000)` -> ~rgb(253, 125, 125)) must be bright pink, NOT dark red!
    let db_base = db_el.text()[0].baseline();
    let mut found_dark_pink_ul = false;
    for y in ((db_base + 5.0) as u32)..=((db_base + 11.0) as u32) {
        for x in ((db_r.x as u32) + 8)..((db_r.x as u32) + 60) {
            let p = dark_px.at(x, y);
            if p[2] > 230 && (105..=145).contains(&p[1]) && (105..=145).contains(&p[0]) {
                found_dark_pink_ul = true;
            }
        }
    }
    assert!(
        found_dark_pink_ul,
        "dark-theme color-mix(currentColor, red) underline must render bright pink"
    );
    // Text-shadow offset +24px must be bright near-white, NOT black!
    let mut found_white_shadow = false;
    for y in ((db_base + 16.0) as u32)..=((db_base + 30.0) as u32) {
        for x in ((db_r.x as u32) + 8)..((db_r.x as u32) + 60) {
            let p = dark_px.at(x, y);
            if p[0] > 180 && p[1] > 180 && p[2] > 180 {
                found_white_shadow = true;
            }
        }
    }
    assert!(
        found_white_shadow,
        "dark-theme text-shadow: currentColor must render bright foreground shadow"
    );
}

#[test]
fn s03_selection_dotted_extent_and_high_contrast_current_color_regressions() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    use zenui::style::theme::Theme;
    use zenui_presentation::Appearance;

    // 1. Non-vacuous GPU pixel verification of `::selection { text-decoration-thickness: from-font }` vs `auto`
    //    AND relative-color math `rgb(from currentColor calc(r * 0.5) g b)` on `::selection`!
    #[component]
    fn SelectionDottedGpuScene() -> MountResult<MountPlan> {
        css! {
            .sel-auto::selection {
                background-color: transparent;
                color: #000000;
                text-decoration-line: underline;
                text-decoration-color: #ff0000;
                text-decoration-thickness: auto;
                text-underline-offset: 10px;
            }
            .sel-ff::selection {
                background-color: transparent;
                color: #000000;
                text-decoration-line: underline;
                text-decoration-color: #ff0000;
                text-decoration-thickness: from-font;
                text-underline-offset: 10px;
            }
            .sel-rel::selection {
                background-color: transparent;
                color: rgb(200 0 0);
            }
        }
        view! {
            <view style="width: 320px; height: 260px; background-color: #ffffff; display: flex; flex-direction: column; gap: 12px; padding: 8px">
                <text-input
                    aria:label="SelThickAuto"
                    class="sel-auto"
                    value="AAAA"
                    style="width: 240px; height: 64px; font-family: Tuffy; font-size: 36px; border: 0; background-color: #ffffff; color: #000000"
                />
                <text-input
                    aria:label="SelThickFromFont"
                    class="sel-ff"
                    value="AAAA"
                    style="width: 240px; height: 64px; font-family: Tuffy; font-size: 36px; border: 0; background-color: #ffffff; color: #000000"
                />
                <text-input
                    aria:label="SelRelMath"
                    class="sel-rel"
                    value="AAAA"
                    style="width: 240px; height: 64px; font-family: Tuffy; font-size: 28px; border: 0; background-color: #ffffff; color: #0000ff; text-decoration-line: underline; text-decoration-color: rgb(from currentColor calc(r * 0.5) g b); text-decoration-thickness: 4px; text-underline-offset: 8px"
                />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <SelectionDottedGpuScene /> })
        .expect("mount sel dotted");
    let s0 = rt.presentation().expect("s0");
    for label in ["SelThickAuto", "SelThickFromFont", "SelRelMath"] {
        let id = s0.find_label(label).unwrap().id();
        rt.select_all_node(id).expect(label);
    }
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache sel dotted");
    let mut render_focused = |label: &str| {
        let id = s0.find_label(label).unwrap().id();
        rt.focus_node(id).expect(label);
        let snap = rt.presentation().expect("snap");
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(320.0, 260.0, 1.0).expect("vp"),
            &test_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("sc");
        let px = render(&context, &sc, format, 320, 260);
        (id, sc, px)
    };

    let mut red_ul_cov = |label: &str| -> u64 {
        let (id, sc, px) = render_focused(label);
        let el = sc.node(id).unwrap();
        let r = el.rect();
        let base = el.text()[0].baseline();
        let mut cov = 0_u64;
        for y in ((base + 7.0) as u32)..=((base + 17.0) as u32) {
            for x in ((r.x as u32) + 4)..((r.right() as u32).min(319) - 4) {
                let p = px.at(x, y);
                cov += u64::from(p[2].saturating_sub(p[0].max(p[1])));
            }
        }
        cov
    };
    let auto_sel_cov = red_ul_cov("SelThickAuto");
    let ff_sel_cov = red_ul_cov("SelThickFromFont");
    assert!(
        ff_sel_cov > 2000 && auto_sel_cov > ff_sel_cov + 2500,
        "selection from-font underline must render strictly thinner than auto: auto={auto_sel_cov} ff={ff_sel_cov}"
    );

    // `rgb(from currentColor calc(r * 0.5) g b)` with `::selection { color: rgb(200 0 0) }` -> dark red `(100, 0, 0)` (BGRA `[0, 0, 100, 255]`).
    let (rel_id, rel_sc, rel_px) = render_focused("SelRelMath");
    let rel_el = rel_sc.node(rel_id).unwrap();
    let rel_base = rel_el.text()[0].baseline();
    let mut found_half_red = false;
    for y in ((rel_base + 7.0) as u32)..=((rel_base + 14.0) as u32) {
        for x in ((rel_el.rect().x as u32) + 8)..((rel_el.rect().x as u32) + 80) {
            let p = rel_px.at(x, y);
            if (85..=115).contains(&p[2]) && p[1] < 20 && p[0] < 20 {
                found_half_red = true;
            }
        }
    }
    assert!(
        found_half_red,
        "selection relative-color calc(r * 0.5) underline must render rgb(100, 0, 0)"
    );

    // 2. `Appearance::Dark` + HighContrast Dark (`window_text = yellow`): border-color: currentColor renders yellow!
    #[component]
    fn HighContrastCcBox() -> MountResult<MountPlan> {
        view! {
            <view style="width: 160px; height: 80px; background-color: #000000; padding: 12px">
                <view aria:label="HcBorder" style="width: 120px; height: 40px; border: 4px solid currentColor" />
            </view>
        }
    }
    let mut hc_rt = Runtime::new();
    hc_rt.set_appearance(Appearance::Dark).expect("dark app");
    hc_rt
        .mount(|| view! { <HighContrastCcBox /> })
        .expect("mount hc");
    let hc_snap = hc_rt.presentation().expect("hc snap");
    let hc_theme = Theme::high_contrast(zenui_render::HighContrastColors {
        window: [0, 0, 0, 255],
        window_text: [255, 255, 0, 255],
        button_face: [0, 0, 0, 255],
        button_highlight: [255, 255, 255, 255],
        button_shadow: [128, 128, 128, 255],
        gray_text: [63, 242, 63, 255],
        highlight: [26, 235, 255, 255],
        highlight_text: [0, 0, 0, 255],
        window_frame: [255, 255, 255, 255],
    });
    let hc_sc = Scene::build_cached(
        &hc_snap,
        Viewport::new(160.0, 80.0, 1.0).expect("vp hc"),
        &test_env().with_theme(hc_theme),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("hc sc");
    let hc_px = render(&context, &hc_sc, format, 160, 80);
    let b_rect = hc_sc
        .node(hc_snap.find_label("HcBorder").unwrap().id())
        .unwrap()
        .rect();
    let p_hc = hc_px.at((b_rect.x + 60.0) as u32, (b_rect.y + 2.0) as u32);
    // Yellow in BGRA is `[0, 255, 255, 255]` (R>240, G>240, B<20).
    assert!(
        p_hc[2] > 240 && p_hc[1] > 240 && p_hc[0] < 20,
        "Appearance::Dark + HighContrast border: currentColor must render yellow, got BGRA {p_hc:?}"
    );
}

#[test]
fn s03_compound_current_color_elongated_radial_and_legacy_pseudo_inherit() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;
    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));

    #[component]
    fn CompoundRadialAndLegacyScene() -> MountResult<MountPlan> {
        css! {
            .sel-blue-shadow::selection {
                background-color: #ffffff;
                color: #0000ff;
            }
            text::before {
                content: "PPPP";
                text-decoration-line: inherit;
                text-decoration-color: #ff0000;
                text-decoration-thickness: 4px;
            }
            .rad-40-circle {
                width: 400px;
                height: 400px;
                background-image: radial-gradient(
                    circle 200px at center,
                    #ff0000 0% 2.5%, #0000ff 2.5% 5%, #ff0000 5% 7.5%, #0000ff 7.5% 10%,
                    #ff0000 10% 12.5%, #0000ff 12.5% 15%, #ff0000 15% 17.5%, #0000ff 17.5% 20%,
                    #ff0000 20% 22.5%, #0000ff 22.5% 25%, #ff0000 25% 27.5%, #0000ff 27.5% 30%,
                    #ff0000 30% 32.5%, #0000ff 32.5% 35%, #ff0000 35% 37.5%, #0000ff 37.5% 40%,
                    #ff0000 40% 42.5%, #0000ff 42.5% 45%, #ff0000 45% 47.5%, #0000ff 47.5% 50%,
                    #ff0000 50% 52.5%, #0000ff 52.5% 55%, #ff0000 55% 57.5%, #0000ff 57.5% 60%,
                    #ff0000 60% 62.5%, #0000ff 62.5% 65%, #ff0000 65% 67.5%, #0000ff 67.5% 70%,
                    #ff0000 70% 72.5%, #0000ff 72.5% 75%, #ff0000 75% 77.5%, #0000ff 77.5% 80%,
                    #ff0000 80% 82.5%, #0000ff 82.5% 85%, #ff0000 85% 87.5%, #0000ff 87.5% 90%,
                    #ff0000 90% 92.5%, #0000ff 92.5% 95%, #ff0000 95% 97.5%, #0000ff 97.5% 100%
                );
            }
            .rad-40-ellipse {
                width: 400px;
                height: 12px;
                background-image: radial-gradient(
                    200px 2px at center,
                    #ff0000 0% 2.5%, #0000ff 2.5% 5%, #ff0000 5% 7.5%, #0000ff 7.5% 10%,
                    #ff0000 10% 12.5%, #0000ff 12.5% 15%, #ff0000 15% 17.5%, #0000ff 17.5% 20%,
                    #ff0000 20% 22.5%, #0000ff 22.5% 25%, #ff0000 25% 27.5%, #0000ff 27.5% 30%,
                    #ff0000 30% 32.5%, #0000ff 32.5% 35%, #ff0000 35% 37.5%, #0000ff 37.5% 40%,
                    #ff0000 40% 42.5%, #0000ff 42.5% 45%, #ff0000 45% 47.5%, #0000ff 47.5% 50%,
                    #ff0000 50% 52.5%, #0000ff 52.5% 55%, #ff0000 55% 57.5%, #0000ff 57.5% 60%,
                    #ff0000 60% 62.5%, #0000ff 62.5% 65%, #ff0000 65% 67.5%, #0000ff 67.5% 70%,
                    #ff0000 70% 72.5%, #0000ff 72.5% 75%, #ff0000 75% 77.5%, #0000ff 77.5% 80%,
                    #ff0000 80% 82.5%, #0000ff 82.5% 85%, #ff0000 85% 87.5%, #0000ff 87.5% 90%,
                    #ff0000 90% 92.5%, #0000ff 92.5% 95%, #ff0000 95% 97.5%, #0000ff 97.5% 100%
                );
            }
        }
        view! {
            <view style="display: flex; flex-direction: column; width: 440px; height: 620px; padding: 8px; gap: 8px; background-color: #ffffff">
                <view style="display: flex; flex-direction: row; gap: 12px; color: #ff0000; text-shadow: 0px 14px 0px color-mix(in srgb, currentColor 50%, #ffffff); background-image: linear-gradient(90deg, currentColor 0% 50%, #0000ff 50% 100%)">
                    <view aria:label="InheritGradChild" style="width: 100px; height: 28px; color: #00ff00; background-image: inherit" />
                    <text-input
                        aria:label="InheritShadowSel"
                        class="sel-blue-shadow"
                        value="MMMM"
                        style="flex-grow: 0; width: 120px; height: 46px; font-size: 20px; color: #00ff00; background-color: #ffffff; border: 0px solid transparent; padding: 2px"
                    />
                </view>
                <text
                    aria:label="LegacyUlPseudo"
                    class="underline"
                    style="font-size: 22px; color: #000000; background-color: #ffffff"
                >"H"</text>
                <view aria:label="Radial40Ellipse" class="rad-40-ellipse" />
                <view aria:label="Radial40Circle" class="rad-40-circle" />
            </view>
        }
    }

    let mut rt = Runtime::new();
    rt.mount(|| view! { <CompoundRadialAndLegacyScene /> })
        .expect("mount compound radial legacy");
    let pre = rt.presentation().expect("pre snap");
    let sel_id = pre.find_label("InheritShadowSel").unwrap().id();
    rt.select_all_node(sel_id).expect("select all shadow input");
    rt.focus_node(sel_id).expect("focus shadow input");
    let snap = rt.presentation().expect("snap");
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let sc = Scene::build_cached(
        &snap,
        Viewport::new(440.0, 620.0, 1.0).expect("vp"),
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("scene");
    let px = render(&context, &sc, format, 440, 620);

    // 1. 复合 `background-image: inherit` 子元素使用自身 `color: #00ff00`（左半纯绿，右半纯蓝）。
    let grad_r = sc
        .node(snap.find_label("InheritGradChild").unwrap().id())
        .unwrap()
        .rect();
    let p_left = px.at((grad_r.x + 20.0) as u32, (grad_r.y + 14.0) as u32);
    let p_right = px.at((grad_r.x + 80.0) as u32, (grad_r.y + 14.0) as u32);
    assert!(
        p_left[1] > 235 && p_left[2] < 20 && p_left[0] < 20,
        "inherited gradient left half must render child green, got BGRA {p_left:?}"
    );
    assert!(
        p_right[0] > 235 && p_right[1] < 20 && p_right[2] < 20,
        "inherited gradient right half must render blue, got BGRA {p_right:?}"
    );

    // 2. 选区 `::selection`（白底蓝字）继承父级 `text-shadow` 的 `color-mix(currentColor 50%, white)`，
    //    渲染蓝白混合阴影（R/G ~ 128, B > 220）。
    let sel_el = sc.node(sel_id).unwrap();
    let sel_r = sel_el.rect();
    let mut found_blue_shadow = false;
    for y in ((sel_r.y + 18.0) as u32)..((sel_r.bottom() - 2.0) as u32) {
        for x in ((sel_r.x + 2.0) as u32)..((sel_r.right() - 2.0) as u32) {
            let p = px.at(x, y);
            if p[0] > 215 && (95..=165).contains(&p[1]) && (95..=165).contains(&p[2]) {
                found_blue_shadow = true;
            }
        }
    }
    assert!(
        found_blue_shadow,
        "selected text inheriting parent text-shadow must render blue-mixed shadow pixels"
    );

    // 3. 40 条红蓝交替环带在 400×400 圆与 400×12 狭长椭圆上均保留独立纯红与纯蓝像素，不坍缩为纯紫均色。
    for label in ["Radial40Circle", "Radial40Ellipse"] {
        let r = sc
            .node(snap.find_label(label).unwrap().id())
            .unwrap()
            .rect();
        let mid_y = (r.y + r.height * 0.5) as u32;
        let mut red_hits = 0_u32;
        let mut blue_hits = 0_u32;
        for x in ((r.x + 2.0) as u32)..((r.right() - 2.0) as u32) {
            let p = px.at(x, mid_y);
            if p[2] > 200 && p[0] < 60 && p[1] < 60 {
                red_hits += 1;
            }
            if p[0] > 200 && p[2] < 60 && p[1] < 60 {
                blue_hits += 1;
            }
        }
        assert!(
            red_hits >= 40 && blue_hits >= 40,
            "{label} must preserve alternating red & blue bands across major axis: red_hits={red_hits} blue_hits={blue_hits}"
        );
    }

    // 4. `underline` 宿主搭配 `::before { text-decoration-line: inherit; text-decoration-color: #ff0000 }`：
    //    在生成的 `"PPPP"` 伪元素下方渲染红色下划线像素。
    let ul_host_id = snap.find_label("LegacyUlPseudo").unwrap().id();
    let ul_before = sc
        .pseudo_element(ul_host_id, zenui_render::PseudoSlot::Before)
        .expect("LegacyUlPseudo ::before");
    let br = ul_before.rect();
    let mut red_ul_pixels = 0_u32;
    for y in (br.y as u32)..((br.bottom() + 4.0).min(619.0) as u32) {
        for x in (br.x as u32)..((br.right()).min(439.0) as u32) {
            let p = px.at(x, y);
            if p[2] > 200 && p[1] < 60 && p[0] < 60 {
                red_ul_pixels += 1;
            }
        }
    }
    assert!(
        red_ul_pixels >= 30,
        "legacy underline projected to ::before must paint red underline pixels under generated text, got {red_ul_pixels}"
    );
}

#[test]
fn s03_decoration_propagation_selection_non_inhibition_caret_and_budget_exhaustion_pixels() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn DecSelCaretScene() -> MountResult<MountPlan> {
        css! {
            .sel-keep-none::selection {
                text-decoration-line: none;
                background-color: #ffffff;
                color: #000000;
            }
            .sel-keep-short::selection {
                text-decoration: none;
                background-color: #ffffff;
                color: #000000;
            }
            .sel-add-over::selection {
                text-decoration-line: overline;
                text-decoration-color: #00ff00;
                text-decoration-thickness: 3px;
                background-color: #ffffff;
                color: #000000;
            }
            .caret-muted-ph::placeholder {
                color: #ff0000;
            }
            .sel-prop-restyle::selection {
                text-decoration-color: #00ff00;
                text-underline-offset: 14px;
                background-color: #ffffff;
                color: #000000;
            }
        }
        view! {
            <view style="width: 560px; height: 480px; background-color: #ffffff; display: flex; flex-direction: column; gap: 12px; padding: 12px">
                <view
                    style="position: relative; display: flex; flex-direction: row; gap: 18px; color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 3px; text-underline-offset: 5px"
                >
                    <text aria:label="PropHit" style="font-size: 20px; color: #000000">"AAAA"</text>
                    <text aria:label="PropStop" style="font-size: 20px; color: #000000; text-decoration-line: none">"BBBB"</text>
                    <view style="position: absolute; left: 260px; top: 0px">
                        <text aria:label="PropAbs" style="font-size: 20px; color: #000000">"CCCC"</text>
                    </view>
                </view>
                <view style="display: flex; flex-direction: row; gap: 18px">
                    <view style="visibility: hidden; color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 3px; text-underline-offset: 5px">
                        <text aria:label="VisChild" style="visibility: visible; font-size: 20px; color: #000000">"VVVV"</text>
                    </view>
                    <view style="display: flow-root; width: 140px; color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 3px; text-underline-offset: 5px">
                        <view style="float: left; width: 100px">
                            <text aria:label="BlockFloatNoLine" style="font-size: 20px; color: #000000">"FFFF"</text>
                        </view>
                    </view>
                    <view style="display: flex; width: 140px; color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 3px; text-underline-offset: 5px">
                        <view style="float: left; width: 100px">
                            <text aria:label="FlexFloatHasLine" style="font-size: 20px; color: #000000">"LLLL"</text>
                        </view>
                    </view>
                </view>
                <view style="display: flex; flex-direction: row; gap: 10px">
                    <text-input
                        aria:label="SelNoneKeep"
                        class="sel-keep-none"
                        value="AAAA"
                        style="width: 120px; height: 48px; border: none; padding: 8px 4px; font-size: 20px; background-color: #ffffff; color: #000000; text-decoration-line: underline; text-decoration-color: #ff0000; text-decoration-thickness: 3px; text-underline-offset: 5px"
                    />
                    <text-input
                        aria:label="SelShortKeep"
                        class="sel-keep-short"
                        value="AAAA"
                        style="width: 120px; height: 48px; border: none; padding: 8px 4px; font-size: 20px; background-color: #ffffff; color: #000000; text-decoration-line: underline; text-decoration-style: wavy; text-decoration-color: #ff0000; text-decoration-thickness: 3px; text-underline-offset: 5px"
                    />
                    <text-input
                        aria:label="SelAddOver"
                        class="sel-add-over"
                        value="AAAA"
                        style="width: 120px; height: 48px; border: none; padding: 8px 4px; font-size: 20px; background-color: #ffffff; color: #000000; text-decoration-line: underline; text-decoration-color: #ff0000; text-decoration-thickness: 3px; text-underline-offset: 5px"
                    />
                    <view style="color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 3px; text-underline-offset: 5px">
                        <text-input
                            aria:label="ParentOnlySel"
                            class="sel-add-over"
                            value="AAAA"
                            style="width: 120px; height: 48px; border: none; padding: 8px 4px; font-size: 20px; background-color: #ffffff; color: #000000"
                        />
                    </view>
                </view>
                <view style="display: flex; flex-direction: row; gap: 14px">
                    <view style="color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 4px; text-underline-offset: 5px">
                        <text-input
                            aria:label="ParentOnlyRestyleSel"
                            class="sel-prop-restyle"
                            value="AAAA"
                            style="width: 140px; height: 52px; border: none; padding: 8px 4px; font-size: 20px; background-color: #ffffff; color: #000000"
                        />
                    </view>
                    <text-input
                        aria:label="CaretCurrentColor"
                        class="caret-muted-ph"
                        value=""
                        placeholder="P"
                        style="width: 140px; height: 36px; border: none; padding: 4px; font-size: 18px; background-color: #ffffff; color: #00ff00"
                    />
                </view>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <DecSelCaretScene /> })
        .expect("mount dec sel caret");
    let pre = app.presentation().expect("pre");
    let sn_id = pre.find_label("SelNoneKeep").unwrap().id();
    let ss_id = pre.find_label("SelShortKeep").unwrap().id();
    let so_id = pre.find_label("SelAddOver").unwrap().id();
    let ao_id = pre.find_label("ParentOnlySel").unwrap().id();
    let pr_id = pre.find_label("ParentOnlyRestyleSel").unwrap().id();
    let cc_id = pre.find_label("CaretCurrentColor").unwrap().id();
    app.select_all_node(sn_id).expect("sel none");
    app.select_all_node(ss_id).expect("sel short");
    app.select_all_node(so_id).expect("sel over");
    app.select_all_node(ao_id).expect("sel parent only");
    app.select_all_node(pr_id).expect("sel parent restyle");

    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let mut render_dec_focused = |target: NodeId| {
        app.focus_node(target).expect("focus dec sel input");
        let snap = app.presentation().expect("snap");
        let sc = Scene::build_cached(
            &snap,
            Viewport::new(560.0, 480.0, 1.0).expect("vp"),
            &test_env(),
            &InteractionPaths::default(),
            &mut cache,
        )
        .expect("scene");
        let px = render(&context, &sc, format, 560, 480);
        (snap, sc, px)
    };
    let (snap, sc, px) = render_dec_focused(cc_id);

    let count_red = |img: &Pixels, r: zenui_render::Rect, y0: u32, y1: u32| -> u32 {
        let mut n = 0_u32;
        for y in y0..=y1 {
            for x in (r.x as u32)..(r.right() as u32) {
                let p = img.at(x, y);
                if p[2] > 180 && p[1] < 80 && p[0] < 80 {
                    n += 1;
                }
            }
        }
        n
    };
    let count_green = |img: &Pixels, r: zenui_render::Rect, y0: u32, y1: u32| -> u32 {
        let mut n = 0_u32;
        for y in y0..=y1 {
            for x in (r.x as u32)..(r.right() as u32) {
                let p = img.at(x, y);
                if p[1] > 180 && p[0] < 80 && p[2] < 80 {
                    n += 1;
                }
            }
        }
        n
    };

    // 1. 祖先红色下划线穿过 PropHit、VisChild 与 FlexFloatHasLine，在 PropStop、PropAbs 与块级 BlockFloatNoLine 处停止。
    for label in ["PropHit", "VisChild", "FlexFloatHasLine"] {
        let el = sc.node(snap.find_label(label).unwrap().id()).unwrap();
        let base = el.text()[0].baseline();
        assert!(
            count_red(&px, el.rect(), (base + 4.0) as u32, (base + 9.0) as u32) >= 40,
            "{label} must paint ancestor red underline"
        );
    }
    for label in ["PropStop", "PropAbs", "BlockFloatNoLine"] {
        let el = sc.node(snap.find_label(label).unwrap().id()).unwrap();
        let base = el.text()[0].baseline();
        assert_eq!(
            count_red(&px, el.rect(), (base + 4.0) as u32, (base + 9.0) as u32),
            0,
            "{label} must have zero ancestor red underline pixels"
        );
    }

    // 2. `::selection { text-decoration-line: none }` 与简写 `text-decoration: none` 均不抑制基线红色下划线。
    for id in [sn_id, ss_id] {
        let (_, f_sc, f_px) = render_dec_focused(id);
        let el = f_sc.node(id).unwrap();
        let base = el.text()[0].baseline();
        assert!(
            count_red(&f_px, el.rect(), (base + 3.0) as u32, (base + 11.0) as u32) >= 30,
            "selection none must not suppress base red underline"
        );
    }

    // 3. `::selection { text-decoration-line: overline; text-decoration-color: rgb(0, 255, 0) }` 对自身装饰与纯祖先传播装饰
    //    均保留基线红色下划线并叠加绿色上划线。
    for id in [so_id, ao_id] {
        let (_, f_sc, f_px) = render_dec_focused(id);
        let el = f_sc.node(id).unwrap();
        let base = el.text()[0].baseline();
        assert!(
            count_red(&f_px, el.rect(), (base + 4.0) as u32, (base + 9.0) as u32) >= 30,
            "selection overline must keep base/propagated red underline intact"
        );
        assert!(
            count_green(
                &f_px,
                el.rect(),
                (base - 19.0).max(0.0) as u32,
                (base - 12.0).max(0.0) as u32
            ) >= 30,
            "selection overline must paint green overline above baseline"
        );
    }

    // 3b. `::selection { text-decoration-color: rgb(0, 255, 0); text-underline-offset: 14px }`（未声明线型）
    //     作用于纯祖先红色下划线时，须扣减原 5px 红色下划线并在 14px 偏移处以祖先 4px 粗细重绘绿色下划线。
    let (_, pr_sc, pr_px) = render_dec_focused(pr_id);
    let pr_el = pr_sc.node(pr_id).unwrap();
    let pr_base = pr_el.text()[0].baseline();
    assert_eq!(
        count_red(
            &pr_px,
            pr_el.rect(),
            (pr_base + 4.0) as u32,
            (pr_base + 10.0) as u32
        ),
        0,
        "selection non-line override must cut out ancestor red underline inside selection slice"
    );
    assert!(
        count_green(
            &pr_px,
            pr_el.rect(),
            (pr_base + 13.0) as u32,
            (pr_base + 19.0) as u32
        ) >= 40,
        "selection non-line override must repaint ancestor underline in green at overridden 14px offset"
    );

    // 4. `caret-color: auto` 在元素显式声明 `color: rgb(0, 255, 0)` 且存在红色 `::placeholder` 时仍绘制绿色光标。
    let cc_el = sc.node(cc_id).unwrap();
    let cc_r = cc_el.rect();
    assert!(
        count_green(&px, cc_r, cc_r.y as u32, cc_r.bottom() as u32) >= 8,
        "caret-color: auto must follow explicit green input color rather than red placeholder"
    );

    // 5. 预算耗尽公开 CSS 回归：4 个 128×128 瓦片填充器耗尽 `MAX_FRAME_BG_TILES` 后，
    //    远心超扁径向渐变（`FarRadial`，单瓦片单叶上限）保持均匀无错位蓝带，
    //    单瓦片多叶 `BuiltGradient::Layered`（`RadialCore`，`cost_per_tile == 2`）受剩余预算约束退化为均匀均色单矩形；
    //    独立满预算正对照确认后者确实命中 `RadialCore`（中心红核、四角纯蓝）。
    #[component]
    fn FreshLayeredRadialControl() -> MountResult<MountPlan> {
        view! {
            <view style="width: 100px; height: 100px; background-color: #ffffff">
                <view
                    aria:label="FreshLayered"
                    style="width: 80px; height: 80px; background-image: radial-gradient(circle closest-side at 50% 50%, #ff0000 50%, #0000ff 50.0001%); background-repeat: no-repeat"
                />
            </view>
        }
    }
    let mut ctrl_app = Runtime::new();
    ctrl_app
        .mount(|| view! { <FreshLayeredRadialControl /> })
        .expect("mount fresh layered control");
    let ctrl_snap = ctrl_app.presentation().expect("ctrl snap");
    let ctrl_sc = Scene::build_cached(
        &ctrl_snap,
        Viewport::new(100.0, 100.0, 1.0).expect("vp"),
        &test_env(),
        &InteractionPaths::default(),
        &mut SceneCache::new(),
    )
    .expect("ctrl sc");
    let ctrl_px = render(&context, &ctrl_sc, format, 100, 100);
    let cr = ctrl_sc
        .node(ctrl_snap.find_label("FreshLayered").unwrap().id())
        .unwrap()
        .rect();
    let ctrl_center = ctrl_px.at(cr.x as u32 + 40, cr.y as u32 + 40);
    let ctrl_corner = ctrl_px.at(cr.x as u32 + 70, cr.y as u32 + 70);
    assert!(
        ctrl_center[2] > 200 && ctrl_center[0] < 50 && ctrl_corner[0] > 200 && ctrl_corner[2] < 50,
        "fresh budget control must render distinct red RadialCore center and blue outer corner: center={ctrl_center:?} corner={ctrl_corner:?}"
    );

    #[component]
    fn BudgetExhaustionRadialScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 300px; height: 420px; background-color: #ffffff; display: flex; flex-wrap: wrap">
                <view style="width: 128px; height: 128px; background-image: linear-gradient(45deg, #ff0000, #0000ff); background-size: 1px 1px" />
                <view style="width: 128px; height: 128px; background-image: linear-gradient(45deg, #ff0000, #0000ff); background-size: 1px 1px" />
                <view style="width: 128px; height: 128px; background-image: linear-gradient(45deg, #ff0000, #0000ff); background-size: 1px 1px" />
                <view style="width: 128px; height: 128px; background-image: linear-gradient(45deg, #ff0000, #0000ff); background-size: 1px 1px" />
                <view
                    aria:label="ExhaustedRadial"
                    style="width: 60px; height: 20px; background-image: radial-gradient(ellipse 16777216px 20px at 16777216px 10px, #ff0000 0%, #ff0000 10%, #0000ff 10%, #0000ff 100%)"
                />
                <view
                    aria:label="ExhaustedLayered"
                    style="width: 80px; height: 80px; background-image: radial-gradient(circle closest-side at 50% 50%, #ff0000 50%, #0000ff 50.0001%); background-repeat: no-repeat"
                />
            </view>
        }
    }
    let mut b_app = Runtime::new();
    b_app
        .mount(|| view! { <BudgetExhaustionRadialScene /> })
        .expect("mount budget exhaustion");
    let b_snap = b_app.presentation().expect("b snap");
    let b_sc = Scene::build_cached(
        &b_snap,
        Viewport::new(300.0, 420.0, 1.0).expect("vp"),
        &test_env(),
        &InteractionPaths::default(),
        &mut SceneCache::new(),
    )
    .expect("b sc");
    let b_px = render(&context, &b_sc, format, 300, 420);
    let er = b_sc
        .node(b_snap.find_label("ExhaustedRadial").unwrap().id())
        .unwrap()
        .rect();
    let rad_left = b_px.at(er.x as u32 + 5, er.y as u32 + 10);
    let rad_right = b_px.at(er.x as u32 + 50, er.y as u32 + 10);
    for ch in 0..3 {
        assert!(
            rad_left[ch].abs_diff(rad_right[ch]) <= 2,
            "budget-exhausted ultra-flat radial must degrade to uniform solid average: left={rad_left:?} right={rad_right:?}"
        );
    }
    assert!(
        rad_left[0] > 180 && rad_left[2] < 80,
        "budget-exhausted FarRadial single-leaf output must stay uniform blue without LUT displacement, got {rad_left:?}"
    );
    let el = b_sc
        .node(b_snap.find_label("ExhaustedLayered").unwrap().id())
        .unwrap()
        .rect();
    let exh_center = b_px.at(el.x as u32 + 40, el.y as u32 + 40);
    let exh_corner = b_px.at(el.x as u32 + 70, el.y as u32 + 70);
    for ch in 0..3 {
        assert!(
            exh_center[ch].abs_diff(exh_corner[ch]) <= 2,
            "budget-exhausted single-tile Layered RadialCore must collapse to uniform solid average: center={exh_center:?} corner={exh_corner:?}"
        );
    }
    assert!(
        exh_center[0] > 150 && exh_center[2] > 20 && exh_center[2] < 100,
        "collapsed 20%-red/80%-blue Layered RadialCore average must be uniform blue-purple (no red center bypass), got {exh_center:?}"
    );

    // 6. 选区切片水平裁剪（防 `dotted` 圆帽与 `wavy` 斜切描边溢出至未选区）、离屏组合 restyle 预裁剪可见性，
    //    以及全选覆盖自身粗 `dotted` 装饰线时不残留首尾红帽残影。
    #[component]
    fn SelectionSliceClipAndOffscreenScene() -> MountResult<MountPlan> {
        css! {
            .sel-dot::selection {
                text-decoration-line: underline;
                text-decoration-style: dotted;
                text-decoration-thickness: 8px;
                text-underline-offset: 6px;
                text-decoration-color: #ff0000;
                background-color: #ffffff;
                color: #000000;
            }
            .sel-wavy::selection {
                text-decoration-line: underline;
                text-decoration-style: wavy;
                text-decoration-thickness: 8px;
                text-underline-offset: 8px;
                text-decoration-color: #ff0000;
                background-color: #ffffff;
                color: #000000;
            }
            .sel-dot-recolor::selection {
                text-decoration-color: #00ff00;
                background-color: #ffffff;
                color: #000000;
            }
            .offscreen-restyle::selection {
                text-decoration-thickness: 30px;
                text-decoration-style: double;
                text-decoration-color: #00ff00;
                background-color: #ffffff;
                color: #000000;
            }
        }
        view! {
            <view style="width: 320px; height: 280px; overflow: hidden; background-color: #ffffff; display: flex; flex-direction: column">
                <view style="margin-top: -130px; color: #ff0000; text-decoration-line: underline; text-decoration-thickness: 2px; text-underline-offset: 100px">
                    <text-input
                        aria:label="OffscreenGreenRestyle"
                        class="offscreen-restyle"
                        value="AAAA"
                        style="width: 180px; height: 20px; border: none; padding: 0px; font-size: 16px; background-color: #ffffff; color: #000000"
                    />
                </view>
                <view style="margin-top: 180px; display: flex; flex-direction: column; gap: 16px; padding-left: 24px">
                    <text-input
                        aria:label="DotPartial"
                        class="sel-dot"
                        value="WXYZ"
                        style="width: 160px; height: 40px; padding: 12px; border: none; font-size: 16px; background-color: #ffffff; color: #000000"
                    />
                    <text-input
                        aria:label="WavyPartial"
                        class="sel-wavy"
                        value="WXYZ"
                        style="width: 160px; height: 48px; padding: 12px; border: none; font-size: 16px; background-color: #ffffff; color: #000000"
                    />
                    <text-input
                        aria:label="DotFullRecolor"
                        class="sel-dot-recolor"
                        value="ABCD"
                        style="width: 160px; height: 40px; padding: 12px; border: none; font-size: 16px; background-color: #ffffff; color: #000000; text-decoration-line: underline; text-decoration-style: dotted; text-decoration-thickness: 8px; text-underline-offset: 6px; text-decoration-color: #ff0000"
                    />
                </view>
            </view>
        }
    }
    let mut s_app = Runtime::new();
    s_app
        .mount(|| view! { <SelectionSliceClipAndOffscreenScene /> })
        .expect("mount selection slice clip scene");
    let s_snap0 = s_app.presentation().expect("s snap0");
    let off_id = s_snap0.find_label("OffscreenGreenRestyle").unwrap().id();
    let dot_id = s_snap0.find_label("DotPartial").unwrap().id();
    let wavy_id = s_snap0.find_label("WavyPartial").unwrap().id();
    let recolor_id = s_snap0.find_label("DotFullRecolor").unwrap().id();
    s_app.select_all_node(off_id).expect("select offscreen");
    s_app
        .set_selection_node(dot_id, 1, 2)
        .expect("select mid char dot");
    s_app
        .set_selection_node(wavy_id, 1, 2)
        .expect("select mid char wavy");
    s_app
        .select_all_node(recolor_id)
        .expect("select all dot recolor");
    let mut s_cache = SceneCache::new();
    let mut render_slice_focused = |target: NodeId| {
        s_app.focus_node(target).expect("focus slice input");
        let s_snap = s_app.presentation().expect("s snap");
        let s_sc = Scene::build_cached(
            &s_snap,
            Viewport::new(320.0, 280.0, 1.0).expect("vp"),
            &test_env(),
            &InteractionPaths::default(),
            &mut s_cache,
        )
        .expect("s sc");
        let s_px = render(&context, &s_sc, format, 320, 280);
        (s_sc, s_px)
    };

    let count_red_box = |img: &Pixels, x0: u32, x1: u32, y0: u32, y1: u32| -> usize {
        let mut n = 0usize;
        for y in y0.min(280)..y1.min(280) {
            for x in x0.min(320)..x1.min(320) {
                let p = img.at(x, y);
                if p[2] > 180 && p[1] < 80 && p[0] < 80 {
                    n += 1;
                }
            }
        }
        n
    };
    let count_green_box = |img: &Pixels, x0: u32, x1: u32, y0: u32, y1: u32| -> usize {
        let mut n = 0usize;
        for y in y0.min(280)..y1.min(280) {
            for x in x0.min(320)..x1.min(320) {
                let p = img.at(x, y);
                if p[1] > 180 && p[2] < 80 && p[0] < 80 {
                    n += 1;
                }
            }
        }
        n
    };

    // 6a. 离屏输入经组合祖先偏移 + 选区粗双线重绘的绿色下划线必须真实渲染入视口顶部 `[0, 48]`。
    let (_off_sc, off_px) = render_slice_focused(off_id);
    assert!(
        count_green_box(&off_px, 0, 180, 0, 48) >= 40,
        "offscreen combined ancestor+selection restyled underline must paint green pixels into visible viewport"
    );

    // 6b. `dotted` 与 `wavy` 单字选区装饰线必须严格落在选区水平范围 `[sel.x, sel.right()]` 内，左右零红像素溢出。
    for (id, label, band_lo, band_hi) in [
        (dot_id, "DotPartial", 4.0_f32, 18.0_f32),
        (wavy_id, "WavyPartial", 0.0_f32, 24.0_f32),
    ] {
        let (s_sc, s_px) = render_slice_focused(id);
        let el = s_sc.node(id).unwrap();
        let sel_r = s_sc
            .decorations()
            .iter()
            .find(|d| d.node() == id && d.kind() == zenui_render::DecorationKind::Selection)
            .expect("selection rect")
            .rect();
        let base = el.text()[0].baseline();
        let y0 = (base + band_lo).max(0.0) as u32;
        let y1 = (base + band_hi).min(280.0) as u32;
        let sx0 = sel_r.x.floor().max(0.0) as u32;
        let sx1 = sel_r.right().ceil().min(320.0) as u32;
        let inside = count_red_box(&s_px, sx0, sx1, y0, y1);
        let left_bleed = count_red_box(
            &s_px,
            el.rect().x.max(0.0) as u32,
            sx0.saturating_sub(1),
            y0,
            y1,
        );
        let right_bleed = count_red_box(
            &s_px,
            (sx1 + 1).min(320),
            el.rect().right().min(320.0) as u32,
            y0,
            y1,
        );
        assert!(
            inside >= 12,
            "{label} must paint red selection decoration inside [{sx0}, {sx1}], got {inside}"
        );
        assert_eq!(
            left_bleed, 0,
            "{label} must not bleed red decoration pixels left of selection slice x={sx0}"
        );
        assert_eq!(
            right_bleed, 0,
            "{label} must not bleed red decoration pixels right of selection slice x={sx1}"
        );
    }

    // 6c. 全选重染色自身 8px 红色 `dotted` 下划线时，绿色选区点线完整绘制且左右首尾不残留任何红色圆帽残影。
    {
        let (s_sc, s_px) = render_slice_focused(recolor_id);
        let el = s_sc.node(recolor_id).unwrap();
        let base = el.text()[0].baseline();
        let y0 = (base + 4.0).max(0.0) as u32;
        let y1 = (base + 18.0).min(280.0) as u32;
        let x0 = el.rect().x.max(0.0) as u32;
        let x1 = el.rect().right().min(320.0) as u32;
        assert!(
            count_green_box(&s_px, x0, x1, y0, y1) >= 24,
            "full selection over own dotted underline must render green dots"
        );
        assert_eq!(
            count_red_box(&s_px, x0, x1, y0, y1),
            0,
            "full selection over own 8px dotted underline must cut out red end-cap stubs completely"
        );
    }
}

#[test]
fn s04_group_opacity_prevents_overlapping_child_bleed_through() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view style="position: relative; width: 120px; height: 120px; background-color: #ff0000">
                <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; opacity: 0.5">
                    <view style="position: absolute; left: 0; top: 0; width: 80px; height: 80px; background-color: #00ff00" />
                    <view style="position: absolute; left: 20px; top: 20px; width: 80px; height: 80px; background-color: #0000ff" />
                </view>
            </view>
        }
    })
    .expect("mount group opacity fixture");
    let snap = app.presentation().expect("snapshot");
    let sc = scene(&snap, 120.0, 120.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 120, 120);

    // 重叠区中心 (60, 60)：纯蓝子节点完全覆盖纯绿子节点，随后整组以 0.5 叠到纯红底上。
    // BGRA 排列为 [B, G, R, A]：若按真正的组级不透明度合成，绿通道 G 必须接近 0，R≈128，B≈128。
    let overlap = px.at(60, 60);
    assert!(
        overlap[1] <= 3,
        "group opacity must not leak occluded green child through opaque blue child: {overlap:?}"
    );
    assert!(
        (overlap[0] as i32 - 128).abs() <= 6 && (overlap[2] as i32 - 128).abs() <= 6,
        "group opacity 0.5 blue over red must blend to ~(128, 0, 128): {overlap:?}"
    );
}

#[test]
fn s04_clip_path_shapes_evenodd_hole_and_sr_only_pixels() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="bg-surface" style="position: relative; width: 260px; height: 120px">
                <view style="position: absolute; left: 10px; top: 10px; width: 80px; height: 80px; background-color: #ff0000; clip-path: circle(30px at 40px 40px)" />
                <view style="position: absolute; left: 110px; top: 10px; width: 80px; height: 80px; background-color: #0000ff; clip-path: polygon(evenodd, 0px 0px, 80px 0px, 80px 80px, 0px 80px, 0px 0px, 20px 20px, 60px 20px, 60px 60px, 20px 60px, 20px 20px)" />
                <view style="position: absolute; left: 220px; top: 40px; width: 1px; height: 1px; overflow: hidden; background-color: #ff0000; clip-path: inset(50%)" />
            </view>
        }
    })
    .expect("mount clip-path fixture");
    let snap = app.presentation().expect("snapshot");
    let sc = scene(&snap, 260.0, 120.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 260, 120);

    // 圆形中心为红，四角为绿色底面。
    assert_eq!(px.at(50, 50), [0, 0, 255, 255], "inside circle is red");
    assert_eq!(px.at(14, 14), GREEN_BGRA, "outside circle is surface green");

    // `polygon(evenodd, ...)` 外环为蓝，中心空洞保持绿色底面。
    assert_eq!(px.at(120, 20), [255, 0, 0, 255], "outer ring is blue");
    assert_eq!(px.at(150, 50), GREEN_BGRA, "evenodd center hole is green");

    // `sr-only` (`clip-path: inset(50%)`) 区域零红像素。
    for y in 36..46 {
        for x in 216..226 {
            assert_eq!(
                px.at(x, y),
                GREEN_BGRA,
                "sr-only clip-path: inset(50%) must paint zero pixels at ({x}, {y})"
            );
        }
    }
}

#[test]
fn s04_negative_z_index_paints_between_sc_backdrop_and_foreground_and_clip_barrier() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="bg-surface" style="position: relative; width: 260px; height: 140px">
                // 1. 负 z-index 绘于 SC 根蓝底之上、同级黄块之下。
                <view style="position: absolute; left: 10px; top: 10px; width: 100px; height: 100px; isolation: isolate; background-color: #0000ff">
                    <view style="position: absolute; left: 10px; top: 10px; width: 70px; height: 70px; z-index: -1; background-color: #ff0000" />
                    <view style="position: absolute; left: 40px; top: 40px; width: 50px; height: 50px; background-color: #ffff00" />
                </view>
                // 2. 双层嵌套圆角旋转 `overflow: hidden` + 模糊阴影 + `opacity: 0.8` 组（ClipBarrier N>=2）。
                <view style="position: absolute; left: 130px; top: 10px; width: 110px; height: 110px; border-radius: 20px; overflow: hidden; background-color: #202020">
                    <view style="position: absolute; left: 10px; top: 10px; width: 90px; height: 90px; border-radius: 16px; overflow: hidden; transform: rotate(8deg); opacity: 0.8">
                        <view style="position: absolute; left: 15px; top: 15px; width: 60px; height: 60px; background-color: #ff00ff; box-shadow: 0 4px 8px #000000" />
                    </view>
                </view>
            </view>
        }
    })
    .expect("mount stacking + clip barrier fixture");
    let snap = app.presentation().expect("snapshot");
    let sc = scene(&snap, 260.0, 140.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 260, 140);

    // SC 根左上角仅可见蓝色背景。
    assert_eq!(px.at(15, 15), [255, 0, 0, 255], "SC backdrop is blue");
    // 负 z-index 区域绘在 SC 根蓝底之上 -> 红色。
    assert_eq!(
        px.at(30, 30),
        [0, 0, 255, 255],
        "negative z-index child paints above SC root backdrop"
    );
    // 流内/正层黄块绘在负 z-index 之上 -> 黄色 [0, 255, 255, 255]。
    assert_eq!(
        px.at(60, 60),
        [0, 255, 255, 255],
        "foreground sibling paints above negative z-index child"
    );
    // ClipBarrier 内部中心 (185, 65) 应有高红+高蓝的品红合成像素，外角 (132, 12) 被外层圆角裁掉仍为绿底。
    let center = px.at(185, 65);
    assert!(
        center[0] > 150 && center[2] > 150,
        "nested rounded ClipBarrier + blur shadow + group opacity renders magenta core: {center:?}"
    );
    assert_eq!(
        px.at(132, 12),
        GREEN_BGRA,
        "outer rounded overflow clip survives ClipBarrier un-nest/re-push"
    );
}

#[test]
fn container_checkbox_renders_child_icon_without_native_fallback_square() {
    let Some(context) = context() else {
        return;
    };
    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-row gap-4 p-4 bg-surface">
                <checkbox
                    aria:label="NativeCb"
                    checked={true}
                    style="width: 24px; height: 24px; background-color: #ffffff; accent-color: #00ff00"
                />
                <checkbox
                    aria:label="IconCb"
                    checked={true}
                    style="width: 24px; height: 24px; background-color: #ffffff; accent-color: #00ff00; color: #ff0000"
                >
                    <icon aria:label="CheckGlyph" glyph={zenui_icons_lucide::CHECK} class="size-4" />
                </checkbox>
            </view>
        }
    })
    .expect("mount container checkbox fixture");
    let snap = app.presentation().expect("snapshot");
    let sc = scene(&snap, 120.0, 60.0, 1.0);
    let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 120, 60);

    let native_rect = sc
        .node(snap.find_label("NativeCb").unwrap().id())
        .unwrap()
        .rect();
    assert_eq!(
        px.at(
            (native_rect.x + native_rect.width / 2.0) as u32,
            (native_rect.y + native_rect.height / 2.0) as u32,
        ),
        GREEN_BGRA,
        "childless checked checkbox still draws its native accent-color indicator"
    );

    let icon_cb_rect = sc
        .node(snap.find_label("IconCb").unwrap().id())
        .unwrap()
        .rect();
    let mut saw_red_icon = false;
    let mut saw_green_fallback = false;
    for y in (icon_cb_rect.y as u32)..(icon_cb_rect.bottom() as u32) {
        for x in (icon_cb_rect.x as u32)..(icon_cb_rect.right() as u32) {
            let p = px.at(x, y);
            if p[2] > 180 && p[1] < 80 && p[0] < 80 {
                saw_red_icon = true;
            }
            if p[1] > 180 && p[2] < 80 && p[0] < 80 {
                saw_green_fallback = true;
            }
        }
    }
    assert!(
        saw_red_icon,
        "container checkbox must paint its child <icon name=\"check\">"
    );
    assert!(
        !saw_green_fallback,
        "container checkbox with children must not draw the native accent-color fallback square"
    );
}

#[test]
fn shadcn_button_renders_all_six_variants_across_light_dark_high_contrast_and_rings() {
    use zenui::shadcn::{Button, ButtonSize, ButtonVariant};

    let Some(context) = context() else {
        return;
    };

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-col gap-3 p-4 bg-background w-full h-full">
                <view class="flex flex-row gap-2 items-center">
                    <Button aria:label="VarDefault" variant={ButtonVariant::Default}>"Default"</Button>
                    <Button aria:label="VarOutline" variant={ButtonVariant::Outline}>"Outline"</Button>
                    <Button aria:label="VarSecondary" variant={ButtonVariant::Secondary}>"Secondary"</Button>
                    <Button aria:label="VarGhost" variant={ButtonVariant::Ghost}>"Ghost"</Button>
                    <Button aria:label="VarDestructive" variant={ButtonVariant::Destructive}>"Delete"</Button>
                    <Button aria:label="VarLink" variant={ButtonVariant::Link}>"Link"</Button>
                </view>
                <view class="flex flex-row gap-3 items-center">
                    <Button aria:label="InvalidBtn" variant={ButtonVariant::Outline} aria:invalid={true}>"Invalid"</Button>
                    <Button aria:label="IconBtn" variant={ButtonVariant::Default} size={ButtonSize::Icon}>
                        <icon glyph={zenui_icons_lucide::CHECK} />
                    </Button>
                </view>
            </view>
        }
    })
    .expect("mount shadcn button GPU matrix");

    let snap = app.presentation().expect("snapshot");
    let variants = [
        "VarDefault",
        "VarOutline",
        "VarSecondary",
        "VarGhost",
        "VarDestructive",
        "VarLink",
        "InvalidBtn",
        "IconBtn",
    ];
    let viewport = Viewport::new(560.0, 120.0, 1.0).expect("viewport");
    let light_env = SceneEnv::default().with_theme(zenui::style::theme::Theme::light());
    let dark_env = SceneEnv::default().with_theme(zenui::style::theme::Theme::dark());
    let hc_env = SceneEnv::default()
        .with_theme(zenui::style::theme::Theme::light())
        .with_high_contrast(true)
        .with_forced_colors(true);

    let mut light_pixels_opt = None;
    let mut dark_pixels_opt = None;

    for (name, env) in [
        ("light", &light_env),
        ("dark", &dark_env),
        ("high_contrast", &hc_env),
    ] {
        let sc = Scene::build_with(&snap, viewport, env, &InteractionPaths::default())
            .expect("build shadcn button scene");
        let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 560, 120);
        let bg_pixel = px.at(2, 2);

        for label in variants {
            let id = snap.find_label(label).expect(label).id();
            let rect = sc.node(id).expect(label).rect();
            assert!(
                rect.width >= 24.0 && rect.height >= 24.0,
                "{name}/{label} must have non-degenerate layout rect: {rect:?}"
            );
            let x0 = rect.x.max(0.0) as u32;
            let y0 = rect.y.max(0.0) as u32;
            let x1 = rect.right().min(560.0) as u32;
            let y1 = rect.bottom().min(120.0) as u32;
            let mut non_bg = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if px.at(x, y) != bg_pixel {
                        non_bg += 1;
                    }
                }
            }
            assert!(
                non_bg > 15,
                "{name}/{label} must paint visible pixels (got {non_bg} non-bg pixels in {rect:?})"
            );
        }

        // aria:invalid 按钮应在边框外侧 1-3px 绘制可见的 destructive ring（与纯背景不同）。
        if name == "light" {
            let inv_id = snap.find_label("InvalidBtn").expect("InvalidBtn").id();
            let inv_rect = sc.node(inv_id).expect("InvalidBtn").rect();
            let ring_x = (inv_rect.x + inv_rect.width / 2.0) as u32;
            let ring_y = (inv_rect.y - 2.0).max(0.0) as u32;
            assert_ne!(
                px.at(ring_x, ring_y),
                bg_pixel,
                "aria-invalid:ring-3 must paint visible ring outside InvalidBtn border box"
            );
            light_pixels_opt = Some(px);
        } else if name == "dark" {
            dark_pixels_opt = Some(px);
        }
    }

    assert_ne!(
        light_pixels_opt.unwrap().at(2, 2),
        dark_pixels_opt.unwrap().at(2, 2),
        "Light and Dark themes must produce distinct canvas backgrounds"
    );
}

#[test]
fn shadcn_display_primitives_render_visible_pixels_across_light_dark_and_high_contrast() {
    use zenui::shadcn::{
        Alert, AlertAction, AlertDescription, AlertTitle, AlertVariant, Badge, BadgeVariant,
        Button, ButtonSize, Card, CardAction, CardContent, CardDescription, CardFooter, CardHeader,
        CardTitle, Kbd, KbdGroup, Label, Skeleton, Spinner,
    };

    let Some(context) = context() else {
        return;
    };

    let mut app = Runtime::new();
    app.mount(|| {
        view! {
            <view class="flex flex-col gap-3 p-4 bg-background w-full h-full">
                <Card aria:label="GpuCard" class="w-[520px]">
                    <CardHeader>
                        <CardTitle>"Release Status"</CardTitle>
                        <CardDescription>"Nova display primitives GPU readback"</CardDescription>
                        <CardAction>
                            <Badge aria:label="GpuBadgeDef" variant={BadgeVariant::Default}>"Live"</Badge>
                        </CardAction>
                    </CardHeader>
                    <CardContent class="flex flex-row items-center gap-2">
                        <Badge aria:label="GpuBadgeSec" variant={BadgeVariant::Secondary}>"Secondary"</Badge>
                        <Badge aria:label="GpuBadgeDest" variant={BadgeVariant::Destructive}>"Destructive"</Badge>
                        <Badge aria:label="GpuBadgeOut" variant={BadgeVariant::Outline}>"Outline"</Badge>
                        <KbdGroup>
                            <Kbd aria:label="GpuKbd">"Ctrl"</Kbd>
                        </KbdGroup>
                        <Label aria:label="GpuLabel">"Field"</Label>
                        <Skeleton aria:label="GpuSkel" class="h-4 w-20 animate-none" />
                        <Spinner aria:label="GpuSpin" />
                    </CardContent>
                    <CardFooter>
                        <text class="text-xs text-muted-foreground">"Footer"</text>
                    </CardFooter>
                </Card>

                <Alert aria:label="GpuAlert" variant={AlertVariant::Destructive} class="w-[520px]">
                    <icon glyph={zenui_icons_lucide::CIRCLE_ALERT} />
                    <AlertTitle>"Alert Heading"</AlertTitle>
                    <AlertDescription>"Alert body copy"</AlertDescription>
                    <AlertAction>
                        <Button size={ButtonSize::Xs}>"Fix"</Button>
                    </AlertAction>
                </Alert>
            </view>
        }
    })
    .expect("mount shadcn display GPU fixture");

    let snap = app.presentation().expect("snapshot");
    let targets = [
        "GpuCard",
        "GpuBadgeDef",
        "GpuBadgeSec",
        "GpuBadgeDest",
        "GpuBadgeOut",
        "GpuKbd",
        "GpuLabel",
        "GpuSkel",
        "GpuSpin",
        "GpuAlert",
    ];
    let viewport = Viewport::new(560.0, 280.0, 1.0).expect("viewport");
    let light_env = SceneEnv::default().with_theme(zenui::style::theme::Theme::light());
    let dark_env = SceneEnv::default().with_theme(zenui::style::theme::Theme::dark());
    let hc_env = SceneEnv::default()
        .with_theme(zenui::style::theme::Theme::light())
        .with_high_contrast(true)
        .with_forced_colors(true);

    let mut light_bg = None;
    let mut dark_bg = None;

    for (name, env) in [
        ("light", &light_env),
        ("dark", &dark_env),
        ("high_contrast", &hc_env),
    ] {
        let sc = Scene::build_with(&snap, viewport, env, &InteractionPaths::default())
            .expect("build display primitives scene");
        let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 560, 280);
        let bg_pixel = px.at(2, 2);
        if name == "light" {
            light_bg = Some(bg_pixel);
        } else if name == "dark" {
            dark_bg = Some(bg_pixel);
        }

        for label in targets {
            let id = snap.find_label(label).expect(label).id();
            let rect = sc.node(id).expect(label).rect();
            assert!(
                rect.width >= 14.0 && rect.height >= 14.0,
                "{name}/{label} must have visible layout rect: {rect:?}"
            );
            let x0 = rect.x.max(0.0) as u32;
            let y0 = rect.y.max(0.0) as u32;
            let x1 = rect.right().min(560.0) as u32;
            let y1 = rect.bottom().min(280.0) as u32;
            let mut non_bg = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if px.at(x, y) != bg_pixel {
                        non_bg += 1;
                    }
                }
            }
            assert!(
                non_bg > 8,
                "{name}/{label} must paint visible pixels (got {non_bg} non-bg pixels in {rect:?})"
            );

            if name == "high_contrast" && label == "GpuCard" {
                let mut border_non_bg = 0u32;
                for x in (x0 + 16)..x1.saturating_sub(16) {
                    if px.at(x, y0) != bg_pixel || px.at(x, y0 + 1) != bg_pixel {
                        border_non_bg += 1;
                    }
                    if y1 > 1 && (px.at(x, y1 - 1) != bg_pixel || px.at(x, y1 - 2) != bg_pixel) {
                        border_non_bg += 1;
                    }
                }
                assert!(
                    border_non_bg > 40,
                    "high_contrast/GpuCard must paint its outer forced-colors:border perimeter (got {border_non_bg})"
                );
            }
        }
    }

    assert_ne!(
        light_bg, dark_bg,
        "Light and Dark themes must paint distinct backgrounds"
    );
}

#[test]
fn shadcn_batch2_structure_and_feedback_render_across_light_dark_and_high_contrast() {
    use zenui::shadcn::{
        AspectRatio, Avatar, AvatarBadge, AvatarFallback, AvatarGroup, AvatarGroupCount,
        AvatarImage, AvatarSize, Button, ButtonGroup, ButtonGroupSeparator, ButtonGroupText,
        ButtonSize, ButtonVariant, Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia,
        EmptyMediaVariant, EmptyTitle, Item, ItemActions, ItemContent, ItemDescription, ItemGroup,
        ItemMedia, ItemMediaVariant, ItemTitle, ItemVariant, Marker, MarkerContent, MarkerIcon,
        MarkerVariant, Progress, ProgressIndicator, ProgressLabel, ProgressTrack, ProgressValue,
        Separator,
    };
    use zenui::ui::AvatarLoadingStatus;

    let Some(context) = context() else {
        return;
    };

    let mut pixels = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..32u32 {
            pixels.extend_from_slice(&[(x * 8) as u8, (y * 8) as u8, 200, 255]);
        }
    }
    let info = zenui_render::ImageInfo::new(32, 32)
        .expect("valid image")
        .with_alpha(zenui_render::ImageAlphaMode::Straight);
    let avatar_asset = zenui_render::ImageAsset::from_pixels(info, pixels).expect("avatar asset");
    let images = zenui_render::ImageRegistry::new().with("gpu-avatar", avatar_asset);

    let mut app = Runtime::new();
    app.mount(|| {
        let prog_label = element_ref();
        view! {
            <view class="flex flex-col gap-3 p-4 bg-background w-full h-full">
                <view class="flex flex-row items-center gap-4 bg-transparent">
                    <AvatarGroup>
                        <Avatar aria:label="GpuAvatarImg" size={AvatarSize::Lg} status={AvatarLoadingStatus::Loaded}>
                            <AvatarImage src="gpu-avatar" alt="Ada" status={AvatarLoadingStatus::Loaded} />
                            <AvatarFallback status={AvatarLoadingStatus::Loaded}>"AL"</AvatarFallback>
                            <AvatarBadge aria:label="GpuAvatarBadge" />
                        </Avatar>
                        <Avatar aria:label="GpuAvatarFb" size={AvatarSize::Lg} status={AvatarLoadingStatus::Error}>
                            <AvatarFallback status={AvatarLoadingStatus::Error}>"GH"</AvatarFallback>
                        </Avatar>
                        <AvatarGroupCount aria:label="GpuAvatarCount">"+3"</AvatarGroupCount>
                    </AvatarGroup>

                    <ButtonGroup aria:label="GpuBtnGroup">
                        <ButtonGroupText>"https://"</ButtonGroupText>
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Build"</Button>
                        <ButtonGroupSeparator />
                        <Button variant={ButtonVariant::Outline} size={ButtonSize::Sm}>"Ship"</Button>
                    </ButtonGroup>

                    <AspectRatio aria:label="GpuAspect" ratio={16.0 / 9.0} class="w-24 rounded-md overflow-hidden bg-muted">
                        <image name="gpu-avatar" class="size-full object-cover" />
                    </AspectRatio>
                </view>

                <Separator aria:label="GpuSep" />

                <Progress labelled-by={prog_label} value={65.0} custom_track={true} class="w-[520px]">
                    <ProgressLabel ref={prog_label} value={65.0}>"Upload"</ProgressLabel>
                    <ProgressValue value={65.0} />
                    <ProgressTrack aria:label="GpuProgTrack" value={65.0} class="h-2.5">
                        <ProgressIndicator aria:label="GpuProgInd" value={65.0} />
                    </ProgressTrack>
                </Progress>

                <Marker aria:label="GpuMarker" variant={MarkerVariant::Separator} class="w-[520px]">
                    <MarkerIcon><icon glyph={zenui_icons_lucide::STAR} /></MarkerIcon>
                    <MarkerContent>"Section Divider"</MarkerContent>
                </Marker>

                <view class="grid grid-cols-2 gap-3 w-[520px] bg-transparent">
                    <ItemGroup>
                        <Item aria:label="GpuItem" variant={ItemVariant::Outline}>
                            <ItemMedia variant={ItemMediaVariant::Icon}><icon glyph={zenui_icons_lucide::SHIELD} /></ItemMedia>
                            <ItemContent>
                                <ItemTitle>"Security"</ItemTitle>
                                <ItemDescription>"Protected"</ItemDescription>
                            </ItemContent>
                            <ItemActions>
                                <Button variant={ButtonVariant::Outline} size={ButtonSize::Xs}>"Edit"</Button>
                            </ItemActions>
                        </Item>
                    </ItemGroup>

                    <Empty aria:label="GpuEmpty" class="border p-3 gap-2">
                        <EmptyHeader>
                            <EmptyMedia aria:label="GpuEmptyMedia" variant={EmptyMediaVariant::Icon}>
                                <icon glyph={zenui_icons_lucide::FOLDER} />
                            </EmptyMedia>
                            <EmptyTitle>"Empty"</EmptyTitle>
                            <EmptyDescription>"No files"</EmptyDescription>
                        </EmptyHeader>
                        <EmptyContent>
                            <Button size={ButtonSize::Xs}>"New"</Button>
                        </EmptyContent>
                    </Empty>
                </view>
            </view>
        }
    })
    .expect("mount batch2 GPU fixture");

    let snap = app.presentation().expect("snapshot");
    let targets = [
        "GpuAvatarImg",
        "GpuAvatarFb",
        "GpuAvatarCount",
        "GpuBtnGroup",
        "GpuAspect",
        "GpuProgTrack",
        "GpuProgInd",
        "GpuMarker",
        "GpuItem",
        "GpuEmpty",
        "GpuEmptyMedia",
    ];
    let viewport = Viewport::new(560.0, 360.0, 1.0).expect("viewport");
    let light_env = SceneEnv::default()
        .with_images(images.clone())
        .with_theme(zenui::style::theme::Theme::light());
    let dark_env = SceneEnv::default()
        .with_images(images.clone())
        .with_theme(zenui::style::theme::Theme::dark());
    let hc_env = SceneEnv::default()
        .with_images(images)
        .with_theme(zenui::style::theme::Theme::light())
        .with_high_contrast(true)
        .with_forced_colors(true);

    let mut light_bg = None;
    let mut dark_bg = None;

    for (name, env) in [
        ("light", &light_env),
        ("dark", &dark_env),
        ("high_contrast", &hc_env),
    ] {
        let sc = Scene::build_with(&snap, viewport, env, &InteractionPaths::default())
            .expect("build batch2 scene");
        let px = render(&context, &sc, TextureFormat::Bgra8Unorm, 560, 360);
        let bg_pixel = px.at(2, 2);
        if name == "light" {
            light_bg = Some(bg_pixel);
        } else if name == "dark" {
            dark_bg = Some(bg_pixel);
        }

        // 1px Separator 也必须画出可见像素。
        let sep_rect = sc
            .node(snap.find_label("GpuSep").expect("GpuSep").id())
            .expect("GpuSep node")
            .rect();
        assert!(sep_rect.width > 100.0 && sep_rect.height >= 1.0);
        let sep_y = sep_rect.y.max(0.0) as u32;
        let sep_non_bg = (sep_rect.x.max(0.0) as u32..sep_rect.right().min(560.0) as u32)
            .filter(|&x| px.at(x, sep_y) != bg_pixel)
            .count();
        assert!(
            sep_non_bg > 50,
            "{name}/GpuSep must paint visible 1px border line (got {sep_non_bg})"
        );

        for label in targets {
            let id = snap.find_label(label).expect(label).id();
            let rect = sc.node(id).expect(label).rect();
            assert!(
                rect.width >= 8.0 && rect.height >= 8.0,
                "{name}/{label} must have visible layout rect: {rect:?}"
            );
            let x0 = rect.x.max(0.0) as u32;
            let y0 = rect.y.max(0.0) as u32;
            let x1 = rect.right().min(560.0) as u32;
            let y1 = rect.bottom().min(360.0) as u32;
            let mut non_bg = 0u32;
            for y in y0..y1 {
                for x in x0..x1 {
                    if px.at(x, y) != bg_pixel {
                        non_bg += 1;
                    }
                }
            }
            assert!(
                non_bg > 12,
                "{name}/{label} must paint visible pixels (got {non_bg} non-bg pixels in {rect:?})"
            );
        }
    }

    assert_ne!(
        light_bg, dark_bg,
        "Light and Dark themes must paint distinct backgrounds"
    );
}

#[test]
fn caret_visibility_selection_states_and_pixel_snapped_caret_pixels() {
    let Some(context) = context() else {
        return;
    };
    let format = TextureFormat::Bgra8Unorm;

    #[component]
    fn CaretSelectionMatrixScene() -> MountResult<MountPlan> {
        view! {
            <view style="width: 320px; height: 220px; background-color: #ffffff; display: flex; flex-direction: column; gap: 10px; padding: 10px">
                <text-input
                    aria:label="EditInput"
                    value="Hello world"
                    class="selection:bg-[#0000ff] selection:text-[#ffffff]"
                    style="width: 240px; height: 42px; padding: 8px; border: none; font-size: 18px; background-color: #ffffff; color: #000000; caret-color: #ff0000"
                />
                <text-input
                    aria:label="ReadOnlyInput"
                    value="Read only text"
                    read-only={true}
                    class="selection:bg-[#0000ff] selection:text-[#ffffff]"
                    style="width: 240px; height: 42px; padding: 8px; border: none; font-size: 18px; background-color: #ffffff; color: #000000; caret-color: #ff0000"
                />
                <button aria:label="OtherFocus" style="width: 100px; height: 32px">"Blur"</button>
            </view>
        }
    }

    let mut app = Runtime::new();
    app.mount(|| view! { <CaretSelectionMatrixScene /> })
        .expect("mount caret matrix");
    let pre = app.presentation().expect("pre");
    let edit_id = pre.find_label("EditInput").unwrap().id();
    let ro_id = pre.find_label("ReadOnlyInput").unwrap().id();
    let btn_id = pre.find_label("OtherFocus").unwrap().id();

    let assets = TextAssets::new("Tuffy").with_font(FontAsset::new(TUFFY));
    let mut cache = SceneCache::with_text_assets(assets).expect("cache");
    let vp = Viewport::new(320.0, 220.0, 1.0).expect("vp");

    let count_in = |px: &Pixels, r: zenui_render::Rect, pred: fn([u8; 4]) -> bool| -> u32 {
        let mut n = 0u32;
        for y in (r.y.max(0.0) as u32)..(r.bottom().min(220.0) as u32) {
            for x in (r.x.max(0.0) as u32)..(r.right().min(320.0) as u32) {
                if pred(px.at(x, y)) {
                    n += 1;
                }
            }
        }
        n
    };
    let is_red = |p: [u8; 4]| p[2] > 200 && p[1] < 40 && p[0] < 40;
    let is_blue = |p: [u8; 4]| p[0] > 200 && p[1] < 40 && p[2] < 40;
    let is_inactive_bg = |p: [u8; 4]| {
        (220..=234).contains(&p[0]) && p[0].abs_diff(p[1]) <= 2 && p[1].abs_diff(p[2]) <= 2
    };

    // 0. 基线：未聚焦且无选区时的干净像素，供后续与“未聚焦但保留内部选区”逐像素比对。
    app.focus_node(btn_id)
        .expect("focus blur button for baseline");
    let snap_clean = app.presentation().expect("snap clean");
    let sc_clean = Scene::build_cached(
        &snap_clean,
        vp,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc clean");
    let px_clean = render(&context, &sc_clean, format, 320, 220);

    // 1. 聚焦折叠可编辑输入绘制像素对齐红色光标；系统光标宽度 2px 时像素数约为 1px 的两倍。
    app.focus_node(edit_id).expect("focus edit");
    app.set_caret_node(edit_id, 5).expect("collapsed caret");
    let snap1 = app.presentation().expect("snap1");
    let sc_w1 = Scene::build_cached(
        &snap1,
        vp,
        &test_env().with_caret_width(1.0),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc w1");
    let px_w1 = render(&context, &sc_w1, format, 320, 220);
    let edit_r = sc_w1.node(edit_id).unwrap().rect();
    let red_w1 = count_in(&px_w1, edit_r, is_red);
    assert!(
        red_w1 >= 10,
        "focused collapsed editable input must paint crisp red caret pixels (got {red_w1})"
    );

    let sc_w2 = Scene::build_cached(
        &snap1,
        vp,
        &test_env().with_caret_width(2.0),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc w2");
    let px_w2 = render(&context, &sc_w2, format, 320, 220);
    let red_w2 = count_in(&px_w2, edit_r, is_red);
    assert!(
        red_w2 >= red_w1 + 8,
        "caret_width(2.0) must paint ~2x red caret pixels vs 1.0: w1={red_w1} w2={red_w2}"
    );

    // 2. 聚焦且存在非空选区：绘制蓝色选区底色，且绝不叠画红色插入光标！
    app.select_all_node(edit_id).expect("select all edit");
    let snap_sel = app.presentation().expect("snap sel");
    let sc_sel = Scene::build_cached(
        &snap_sel,
        vp,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc sel");
    let px_sel = render(&context, &sc_sel, format, 320, 220);
    assert!(
        count_in(&px_sel, edit_r, is_blue) >= 80,
        "focused active selection must paint blue selection highlight"
    );
    assert_eq!(
        count_in(&px_sel, edit_r, is_red),
        0,
        "non-empty selection must hide caret beam completely"
    );

    // 3. 失活后台窗口（`window_active(false)`）：保留柔化中性灰选区底色、隐藏蓝色激活底色与红色光标。
    let sc_inactive = Scene::build_cached(
        &snap_sel,
        vp,
        &test_env().with_window_active(false),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc inactive");
    let px_inactive = render(&context, &sc_inactive, format, 320, 220);
    assert_eq!(
        count_in(&px_inactive, edit_r, is_blue),
        0,
        "inactive window must not paint active blue selection color"
    );
    assert_eq!(
        count_in(&px_inactive, edit_r, is_red),
        0,
        "inactive window must hide caret beam"
    );
    let mut inactive_gray_over_white = 0u32;
    for y in (edit_r.y.max(0.0) as u32)..(edit_r.bottom().min(220.0) as u32) {
        for x in (edit_r.x.max(0.0) as u32)..(edit_r.right().min(320.0) as u32) {
            if px_clean.at(x, y) == [255, 255, 255, 255] && is_inactive_bg(px_inactive.at(x, y)) {
                inactive_gray_over_white += 1;
            }
        }
    }
    assert!(
        inactive_gray_over_white >= 300,
        "inactive window must paint muted neutral gray selection highlight over white background (got {inactive_gray_over_white})"
    );

    // 4. 控件自身失焦后（焦点移到按钮）：即使内部保留选区，视觉像素必须与无选区未聚焦基线逐像素完全一致！
    app.focus_node(btn_id).expect("blur edit to button");
    let snap_blur = app.presentation().expect("snap blur");
    let sc_blur = Scene::build_cached(
        &snap_blur,
        vp,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc blur");
    let px_blur = render(&context, &sc_blur, format, 320, 220);
    let mut blur_diff = 0u32;
    for y in (edit_r.y.max(0.0) as u32)..(edit_r.bottom().min(220.0) as u32) {
        for x in (edit_r.x.max(0.0) as u32)..(edit_r.right().min(320.0) as u32) {
            if px_blur.at(x, y) != px_clean.at(x, y) {
                blur_diff += 1;
            }
        }
    }
    assert_eq!(
        blur_diff, 0,
        "unfocused input with stored selection must match unselected baseline pixel-for-pixel"
    );

    // 5. 聚焦只读输入框：允许聚焦但绝不绘制插入光标。
    app.focus_node(ro_id).expect("focus read-only");
    app.set_caret_node(ro_id, 2).expect("caret in read-only");
    let snap_ro = app.presentation().expect("snap ro");
    let sc_ro = Scene::build_cached(
        &snap_ro,
        vp,
        &test_env(),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc ro");
    let px_ro = render(&context, &sc_ro, format, 320, 220);
    let ro_r = sc_ro.node(ro_id).unwrap().rect();
    assert_eq!(
        count_in(&px_ro, ro_r, is_red),
        0,
        "read-only focused input must paint zero caret pixels"
    );

    // 6. 分数 DPI（1.5x）：`caret_width = 1.0` 对齐到精确 2 个物理像素宽，零抗锯齿半透明毛边。
    app.focus_node(edit_id).expect("refocus edit for 1.5x dpi");
    app.set_caret_node(edit_id, 3).expect("caret at 3 for 1.5x");
    let snap_hi = app.presentation().expect("snap hi dpi");
    let vp_hi = Viewport::new(320.0, 220.0, 1.5).expect("1.5x viewport");
    let sc_hi = Scene::build_cached(
        &snap_hi,
        vp_hi,
        &test_env().with_caret_width(1.0),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc 1.5x");
    let px_hi = render(&context, &sc_hi, format, 480, 330);
    let mut sc_hi_hidden = sc_hi.clone();
    sc_hi_hidden.set_caret_visible(false);
    let px_hi_hidden = render(&context, &sc_hi_hidden, format, 480, 330);
    let edit_hi = sc_hi.node(edit_id).unwrap().rect();
    let mut rows_with_caret = 0u32;
    let mut non_solid_diff = 0u32;
    let y0 = ((edit_hi.y * 1.5).floor().max(0.0)) as u32;
    let y1 = ((edit_hi.bottom() * 1.5).ceil().min(330.0)) as u32;
    let x0 = ((edit_hi.x * 1.5).floor().max(0.0)) as u32;
    let x1 = ((edit_hi.right() * 1.5).ceil().min(480.0)) as u32;
    for y in y0..y1 {
        let mut row_diff = 0u32;
        for x in x0..x1 {
            let p = px_hi.at(x, y);
            if p != px_hi_hidden.at(x, y) {
                row_diff += 1;
                if !is_red(p) {
                    non_solid_diff += 1;
                }
            }
        }
        if row_diff > 0 {
            assert_eq!(
                row_diff, 2,
                "1.5x DPI snapped 1px caret must change exactly 2 physical pixels on row {y}, got {row_diff}"
            );
            rows_with_caret += 1;
        }
    }
    assert!(
        rows_with_caret >= 12,
        "1.5x DPI snapped caret must span >= 12 physical rows, got {rows_with_caret}"
    );
    assert_eq!(
        non_solid_diff, 0,
        "1.5x DPI snapped caret must produce zero anti-aliased fringe pixels relative to hidden-caret baseline"
    );

    // 7. 分数 DPI（1.5x）内容盒右缘物理夹取：即使 `overflow: hidden` 且光标贴在 100px 宽盒子右缘，
    //    设备像素夹取后仍保持完整 2px 宽度且绝不越过 `100 * 1.5 = 150` 物理像素边界。
    let mut edge_app = Runtime::new();
    edge_app
        .mount(|| {
            let v = signal(String::from("WWWWWWWW"));
            view! {
                <view style="width: 120px; height: 60px; background-color: rgb(255, 255, 255)">
                    <text-input
                        aria:label="edge_edit"
                        value={v}
                        style="width: 100px; height: 32px; padding: 0px; border-width: 0px; overflow: hidden; text-align: right; color: rgb(20, 20, 20); caret-color: rgb(255, 0, 0)"
                    />
                </view>
            }
        })
        .expect("mount edge caret");
    let edge_id = edge_app
        .presentation()
        .expect("snap edge")
        .find_label("edge_edit")
        .expect("edge_edit")
        .id();
    edge_app.focus_node(edge_id).expect("focus edge");
    edge_app.set_caret_node(edge_id, 8).expect("caret at eof");
    let snap_edge = edge_app.presentation().expect("snap edge eof");
    let vp_edge = Viewport::new(120.0, 60.0, 1.5).expect("1.5x edge viewport");
    let sc_edge = Scene::build_cached(
        &snap_edge,
        vp_edge,
        &test_env().with_caret_width(1.0),
        &InteractionPaths::default(),
        &mut cache,
    )
    .expect("sc edge");
    let px_edge = render(&context, &sc_edge, format, 180, 90);
    let mut sc_edge_hidden = sc_edge.clone();
    sc_edge_hidden.set_caret_visible(false);
    let px_edge_hidden = render(&context, &sc_edge_hidden, format, 180, 90);
    let mut edge_rows = 0u32;
    let mut edge_overflow = 0u32;
    for y in 0..90u32 {
        let mut row_diff = 0u32;
        for x in 0..180u32 {
            let p = px_edge.at(x, y);
            if p != px_edge_hidden.at(x, y) {
                assert!(
                    is_red(p),
                    "1.5x right-edge caret diff pixel at ({x},{y}) must be solid red, got {p:?}"
                );
                if x >= 150 {
                    edge_overflow += 1;
                }
                row_diff += 1;
            }
        }
        if row_diff > 0 {
            assert_eq!(
                row_diff, 2,
                "1.5x right-edge clamped caret must keep full 2 physical pixel width on row {y} (not clipped to 1px), got {row_diff}"
            );
            edge_rows += 1;
        }
    }
    assert!(edge_rows >= 12, "right-edge caret must span >= 12 rows");
    assert_eq!(
        edge_overflow, 0,
        "1.5x right-edge clamped caret must never overdraw past content right edge x=150"
    );
}

#[path = "gpu_suites/containment_and_will_change.rs"]
mod containment_and_will_change;
#[path = "gpu_suites/hybrid_sdf_and_render_graph.rs"]
mod hybrid_sdf_and_render_graph;
#[path = "gpu_suites/s05_filters_and_blending.rs"]
mod s05_filters_and_blending;
#[path = "gpu_suites/s06_motion_and_animations.rs"]
mod s06_motion_and_animations;
#[path = "gpu_suites/s07_damage_closed_encode.rs"]
mod s07_damage_closed_encode;
#[path = "gpu_suites/s08_text_engine.rs"]
mod s08_text_engine;
#[path = "gpu_suites/s09_mask_and_backdrop_filter.rs"]
mod s09_mask_and_backdrop_filter;
#[path = "gpu_suites/scroll_extensions.rs"]
mod scroll_extensions;
#[path = "gpu_suites/shadcn_batch3a.rs"]
mod shadcn_batch3a;
#[path = "gpu_suites/shadcn_batch3b.rs"]
mod shadcn_batch3b;
#[path = "gpu_suites/stage3b1_backend_and_filters.rs"]
mod stage3b1_backend_and_filters;
#[path = "gpu_suites/stage3b2a_spandrel_cmdc_cdbr.rs"]
mod stage3b2a_spandrel_cmdc_cdbr;
#[path = "gpu_suites/stage3b2b_atlas_images_color_glyphs.rs"]
mod stage3b2b_atlas_images_color_glyphs;
#[path = "gpu_suites/stage3b2c_sparse_strips_clip_blend_layers.rs"]
mod stage3b2c_sparse_strips_clip_blend_layers;
#[path = "gpu_suites/stage3b2d_render_graph_v3_zero_vello.rs"]
mod stage3b2d_render_graph_v3_zero_vello;
#[path = "gpu_suites/stage3c1_aot_shader_pipeline.rs"]
mod stage3c1_aot_shader_pipeline;
#[path = "gpu_suites/stage4a1_dual_path_text_and_dithering.rs"]
mod stage4a1_dual_path_text_and_dithering;
#[path = "gpu_suites/stage4a2_extended_analytic_geometry.rs"]
mod stage4a2_extended_analytic_geometry;
#[path = "gpu_suites/stage4b1_hdr_and_optical_materials.rs"]
mod stage4b1_hdr_and_optical_materials;
#[cfg(feature = "optical-material")]
#[path = "gpu_suites/stage4b1_optical_materials.rs"]
mod stage4b1_optical_materials;
#[path = "gpu_suites/stage4b2_scroll_visual_plan_surface_early_z.rs"]
mod stage4b2_scroll_visual_plan_surface_early_z;
#[path = "gpu_suites/stage4b2_tier1s_phase_guard.rs"]
mod stage4b2_tier1s_phase_guard;
#[cfg(feature = "infinite-canvas")]
#[path = "gpu_suites/stage5_infinite_canvas_and_backends.rs"]
mod stage5_infinite_canvas_and_backends;
