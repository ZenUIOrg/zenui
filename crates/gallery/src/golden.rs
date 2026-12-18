//! 确定性离屏黄金：页面矩阵、canonical 绘制记录、检查与更新。
//!
//! 一个单元（cell）是“页面 × 主题 × 窗口缩放 × 方向 × 文本缩放 × 交互
//! 瞬态”的一个组合；每个单元在 headless `Runtime` 里挂载页面、构建
//! [`Scene`]，再把绘制输入投影成稳定的文本记录。记录不含 `NodeId`、指针
//! 地址、时间或字体句柄内部 id：可跨进程与跨机器逐字节比较。
//!
//! 量化是容忍策略：物理几何按 1/4 逻辑像素取整，样式标量按 1/1000 取整，
//! 之后做精确文本比较。黄金文件不参与模糊匹配；任何超出量化的变化都必须
//! 显式更新。失配时把 actual 与首个差异写入 target 下的失败产物目录。

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use zenui::prelude::Runtime;
use zenui::presentation::{
    Appearance, NodeId, PresentationSnapshot, SnapshotElement, SnapshotNode, SnapshotState,
};
use zenui::style::theme::Theme;
use zenui::style::{Color, Direction};
use zenui_render::{
    Decoration, FontData, IconRegistry, IconShape, InteractionPaths, PseudoSceneElement,
    PseudoSlot, Rect, ResolvedStyle, Scene, SceneCache, SceneElement, SceneEnv, SceneLayer,
    TextRun, Viewport,
};

use crate::assets::{HIGH_CONTRAST, gallery_images, text_assets};
use crate::pages::Page;

/// 离屏页面的逻辑视口宽度。
pub const VIEWPORT_WIDTH: f32 = 960.0;
/// 离屏页面的逻辑视口高度。
pub const VIEWPORT_HEIGHT: f32 = 720.0;
/// 黄金文件总量上限；超过时先检查矩阵是否重复存储了非绘制载荷。
pub const GOLDEN_TOTAL_BUDGET_BYTES: u64 = 4 * 1024 * 1024;
/// 单个黄金文件上限。
pub const GOLDEN_FILE_BUDGET_BYTES: u64 = 1024 * 1024;

/// 矩阵使用的主题模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeKind {
    /// 内建浅色主题。
    Light,
    /// 内建深色主题。
    Dark,
    /// 由固定样例系统颜色构造的高对比度主题。
    HighContrast,
}

impl ThemeKind {
    /// 全部主题，按黄金文件中的固定顺序。
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::HighContrast];

    /// 稳定单元键。
    pub const fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
            Self::HighContrast => "high-contrast",
        }
    }

    /// 场景使用的主题值。
    pub fn theme(self) -> Theme {
        match self {
            Self::Light => Theme::light(),
            Self::Dark => Theme::dark(),
            Self::HighContrast => Theme::high_contrast(HIGH_CONTRAST),
        }
    }

    /// 运行时发布的外观；高对比度沿用浅色外观，颜色由主题决定。
    pub const fn appearance(self) -> Appearance {
        match self {
            Self::Dark => Appearance::Dark,
            Self::Light | Self::HighContrast => Appearance::Light,
        }
    }
}

/// 一个黄金矩阵单元。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    /// 页面。
    pub page: Page,
    /// 主题。
    pub theme: ThemeKind,
    /// 窗口缩放百分比；`100` 或 `150`。
    pub window_scale_percent: u16,
    /// 界面方向。
    pub direction: Direction,
    /// 辅助功能文本缩放百分比。
    pub text_scale_percent: u16,
    /// 悬停节点的 `label`；只用于代表性交互单元。
    pub hover: Option<&'static str>,
    /// 按下节点的 `label`；只用于代表性交互单元。
    pub pressed: Option<&'static str>,
    /// 获得焦点的节点 `label`；只用于代表性交互单元。
    pub focus: Option<&'static str>,
    /// 挂载后点击的节点 `label`；只用于代表性交互单元。
    pub click: Option<&'static str>,
}

impl Cell {
    /// 单元头文本；字段顺序固定。
    pub fn header(self) -> String {
        format!(
            "cell page={} theme={} scale={} direction={} text-scale={} hover={} pressed={} focus={} click={}",
            self.page.name(),
            self.theme.name(),
            self.window_scale_percent,
            direction_name(self.direction),
            self.text_scale_percent,
            option(self.hover),
            option(self.pressed),
            option(self.focus),
            option(self.click),
        )
    }
}

/// 一个页面的全部矩阵单元。
pub fn cells(page: Page) -> Vec<Cell> {
    let mut cells = Vec::new();
    for theme in ThemeKind::ALL {
        for scale in [100, 150] {
            cells.push(Cell {
                page,
                theme,
                window_scale_percent: scale,
                direction: Direction::Ltr,
                text_scale_percent: 100,
                hover: None,
                pressed: None,
                focus: None,
                click: None,
            });
        }
    }
    match page {
        Page::Rtl => {
            for theme in ThemeKind::ALL {
                for scale in [100, 150] {
                    cells.push(Cell {
                        page,
                        theme,
                        window_scale_percent: scale,
                        direction: Direction::Rtl,
                        text_scale_percent: 100,
                        hover: None,
                        pressed: None,
                        focus: None,
                        click: None,
                    });
                }
            }
        }
        Page::TextScale => {
            for theme in ThemeKind::ALL {
                for scale in [100, 150] {
                    cells.push(Cell {
                        page,
                        theme,
                        window_scale_percent: scale,
                        direction: Direction::Ltr,
                        text_scale_percent: 150,
                        hover: None,
                        pressed: None,
                        focus: None,
                        click: None,
                    });
                }
            }
        }
        Page::Actions => {
            cells.push(Cell {
                page,
                theme: ThemeKind::Light,
                window_scale_percent: 100,
                direction: Direction::Ltr,
                text_scale_percent: 100,
                hover: Some("Secondary action"),
                pressed: None,
                focus: None,
                click: None,
            });
            cells.push(Cell {
                page,
                theme: ThemeKind::Light,
                window_scale_percent: 100,
                direction: Direction::Ltr,
                text_scale_percent: 100,
                hover: None,
                pressed: Some("Primary action"),
                focus: None,
                click: None,
            });
        }
        Page::Forms => {
            cells.push(Cell {
                page,
                theme: ThemeKind::Light,
                window_scale_percent: 100,
                direction: Direction::Ltr,
                text_scale_percent: 100,
                hover: None,
                pressed: None,
                focus: Some("Email"),
                click: None,
            });
        }
        Page::Overlays => {
            // 基础单元显示默认打开的 Dialog；这个单元从对话框内打开
            // AlertDialog，覆盖确认流的破坏性强调与嵌套模态层。
            cells.push(Cell {
                page,
                theme: ThemeKind::Light,
                window_scale_percent: 100,
                direction: Direction::Ltr,
                text_scale_percent: 100,
                hover: None,
                pressed: None,
                focus: None,
                click: Some("Delete file"),
            });
        }
        _ => {}
    }
    cells
}

/// 全部页面的单元，页面顺序取自 [`Page::ALL`]。
pub fn all_cells() -> Vec<Cell> {
    Page::ALL.iter().flat_map(|page| cells(*page)).collect()
}

/// 离屏渲染一个单元并返回 canonical 绘制记录。
///
/// # Errors
///
/// 页面挂载、快照读取、焦点切换或场景构建失败时返回 [`GoldenError`]。
pub fn render_cell(cell: Cell) -> Result<String, GoldenError> {
    let mut runtime = Runtime::new();
    runtime
        .mount(move || cell.page.mount())
        .map_err(|error| GoldenError::new(format!("mount {}: {error}", cell.page.name())))?;
    runtime
        .set_appearance(cell.theme.appearance())
        .map_err(|error| GoldenError::new(format!("appearance {}: {error}", cell.page.name())))?;
    if let Some(label) = cell.focus {
        let snapshot = runtime
            .presentation()
            .map_err(|error| GoldenError::new(format!("snapshot before focus: {error}")))?;
        let node = snapshot
            .find_label(label)
            .ok_or_else(|| GoldenError::new(format!("focus target `{label}` is not mounted")))?
            .id();
        runtime
            .focus_node(node)
            .map_err(|error| GoldenError::new(format!("focus `{label}`: {error}")))?;
    }
    if let Some(label) = cell.click {
        runtime
            .click_label(label)
            .map_err(|error| GoldenError::new(format!("click `{label}`: {error}")))?;
    }
    let snapshot = runtime
        .presentation()
        .map_err(|error| GoldenError::new(format!("snapshot {}: {error}", cell.page.name())))?;
    let hovered = label_node(&snapshot, cell.hover)?;
    let pressed = label_node(&snapshot, cell.pressed)?;
    let scale = f32::from(cell.window_scale_percent) / 100.0;
    let viewport = Viewport::new(VIEWPORT_WIDTH, VIEWPORT_HEIGHT, scale)
        .map_err(|error| GoldenError::new(format!("viewport: {error}")))?;
    let mut env = SceneEnv::default()
        .with_theme(cell.theme.theme())
        .with_direction(cell.direction)
        .with_text_scale_percent(cell.text_scale_percent)
        .with_high_contrast(cell.theme == ThemeKind::HighContrast)
        .with_reduced_motion(true)
        .with_env_generation(1)
        .with_icons(IconRegistry::new())
        .with_images(gallery_images());
    if hovered.is_some() {
        env = env.with_hovered(hovered);
    }
    if pressed.is_some() {
        env = env.with_pressed(pressed);
    }
    // 场景缓存必须携带随包字体；默认缓存会加载系统字体，跨机器不可复现。
    let mut cache = SceneCache::with_text_assets(text_assets())
        .map_err(|error| GoldenError::new(format!("text assets: {error}")))?;
    let scene = Scene::build_cached(
        &snapshot,
        viewport,
        &env,
        &InteractionPaths::default(),
        &mut cache,
    )
    .map_err(|error| GoldenError::new(format!("scene {}: {error}", cell.page.name())))?;
    Ok(project(&scene, &snapshot, cell, viewport))
}

fn label_node(
    snapshot: &PresentationSnapshot,
    label: Option<&'static str>,
) -> Result<Option<NodeId>, GoldenError> {
    let Some(label) = label else {
        return Ok(None);
    };
    snapshot
        .find_label(label)
        .map(|element| Some(element.id()))
        .ok_or_else(|| GoldenError::new(format!("interaction target `{label}` is not mounted")))
}

/// 一个页面的黄金文件内容。
///
/// # Errors
///
/// 任一单元渲染失败时返回 [`GoldenError`]。
pub fn golden_text(page: Page) -> Result<String, GoldenError> {
    let mut out = String::new();
    out.push_str(
        "# ZenUI gallery paint records; regenerate with \
         `cargo run -p zenui-gallery --locked --bin update-goldens`.\n",
    );
    out.push_str(
        "# units: rects and lengths are quarter logical pixels; scalars are 1/1000; \
         coordinates are content-space unless a line says scene-space.\n",
    );
    let _ = writeln!(out, "# page {}", page.name());
    for cell in cells(page) {
        out.push('\n');
        out.push_str(&render_cell(cell)?);
    }
    Ok(out)
}

/// 全部页面的黄金文件内容，键是页面键。
///
/// # Errors
///
/// 任一单元渲染失败时返回 [`GoldenError`]。
pub fn golden_files() -> Result<BTreeMap<&'static str, String>, GoldenError> {
    let mut files = BTreeMap::new();
    for page in Page::ALL {
        files.insert(page.name(), golden_text(page)?);
    }
    Ok(files)
}

/// 仓库内的黄金文件目录。
pub fn golden_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("goldens")
}

/// 失配产物的目录；尊重 `CARGO_TARGET_DIR`，否则使用 workspace 的 `target/`。
pub fn artifact_directory() -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => PathBuf::from(dir).join("gallery-artifacts"),
        None => Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join("gallery-artifacts"),
    }
}

/// 一次检查中单个页面的失配。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoldenMismatch {
    /// 页面键。
    pub page: &'static str,
    /// 写入的 actual 记录。
    pub actual_path: PathBuf,
    /// 写入的首个差异说明。
    pub diff_path: PathBuf,
    /// 首个差异的摘要。
    pub summary: String,
}

/// `check_workspace` 的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CheckReport {
    /// 检查的页面数。
    pub pages: usize,
    /// 内容不同的页面。
    pub mismatches: Vec<GoldenMismatch>,
    /// 缺失的黄金文件。
    pub missing: Vec<&'static str>,
    /// 没有对应页面的孤儿文件。
    pub orphans: Vec<String>,
    /// 生成内容的总字节数。
    pub bytes: u64,
    /// 最大的单文件字节数。
    pub max_file_bytes: u64,
}

impl CheckReport {
    /// 是否所有页面都逐字节匹配且没有缺失或孤儿。
    pub fn is_ok(&self) -> bool {
        self.mismatches.is_empty() && self.missing.is_empty() && self.orphans.is_empty()
    }

    /// 可直接放进断言消息的摘要。
    pub fn message(&self) -> String {
        let mut out = format!(
            "{} pages, {} bytes, largest {} bytes",
            self.pages, self.bytes, self.max_file_bytes
        );
        for page in &self.missing {
            let _ = write!(out, "\nmissing golden: {page}");
        }
        for orphan in &self.orphans {
            let _ = write!(out, "\norphan golden: {orphan}");
        }
        for mismatch in &self.mismatches {
            let _ = write!(
                out,
                "\n{}: {}\n  actual: {}\n  diff: {}",
                mismatch.page,
                mismatch.summary,
                mismatch.actual_path.display(),
                mismatch.diff_path.display()
            );
        }
        out
    }
}

/// 检查仓库内的黄金文件；失配时写入失败产物。
///
/// # Errors
///
/// 黄金目录无法读取、生成失败或产物无法写入时返回 [`GoldenError`]。
pub fn check_workspace() -> Result<CheckReport, GoldenError> {
    let directory = golden_directory();
    let generated = golden_files()?;
    let mut report = CheckReport {
        pages: Page::ALL.len(),
        ..CheckReport::default()
    };
    for (name, actual) in &generated {
        let name = *name;
        report.bytes += actual.len() as u64;
        report.max_file_bytes = report.max_file_bytes.max(actual.len() as u64);
        let path = directory.join(format!("{name}.golden"));
        let expected = match fs::read_to_string(&path) {
            Ok(expected) => expected,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                report.missing.push(name);
                continue;
            }
            Err(error) => {
                return Err(GoldenError::new(format!(
                    "read {}: {error}",
                    path.display()
                )));
            }
        };
        if expected != *actual {
            report
                .mismatches
                .push(write_failure_artifacts(name, &expected, actual)?);
        }
    }
    for orphan in list_orphans(&directory)? {
        report.orphans.push(orphan);
    }
    Ok(report)
}

/// 用当前渲染结果重写全部黄金文件，并删除孤儿文件。
///
/// # Errors
///
/// 生成失败或目录写入失败时返回 [`GoldenError`]。
pub fn update_workspace() -> Result<UpdateReport, GoldenError> {
    let directory = golden_directory();
    fs::create_dir_all(&directory)
        .map_err(|error| GoldenError::new(format!("create {}: {error}", directory.display())))?;
    let generated = golden_files()?;
    let mut report = UpdateReport::default();
    for (name, text) in &generated {
        let path = directory.join(format!("{name}.golden"));
        let temporary = directory.join(format!("{name}.golden.tmp"));
        fs::write(&temporary, text)
            .map_err(|error| GoldenError::new(format!("write {}: {error}", temporary.display())))?;
        fs::rename(&temporary, &path)
            .map_err(|error| GoldenError::new(format!("replace {}: {error}", path.display())))?;
        report.written += 1;
        report.bytes += text.len() as u64;
        report.max_file_bytes = report.max_file_bytes.max(text.len() as u64);
    }
    for orphan in list_orphans(&directory)? {
        let path = directory.join(&orphan);
        fs::remove_file(&path)
            .map_err(|error| GoldenError::new(format!("remove {}: {error}", path.display())))?;
        report.removed.push(orphan);
    }
    Ok(report)
}

/// `update_workspace` 的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateReport {
    /// 写入的页面数。
    pub written: usize,
    /// 删除的孤儿文件名。
    pub removed: Vec<String>,
    /// 写入的总字节数。
    pub bytes: u64,
    /// 最大的单文件字节数。
    pub max_file_bytes: u64,
}

fn list_orphans(directory: &Path) -> Result<Vec<String>, GoldenError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(GoldenError::new(format!(
                "read {}: {error}",
                directory.display()
            )));
        }
    };
    let known: Vec<&str> = Page::ALL.iter().map(|page| page.name()).collect();
    let mut orphans = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| GoldenError::new(format!("read golden entry: {error}")))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".golden") else {
            continue;
        };
        if !known.contains(&stem) {
            orphans.push(name);
        }
    }
    orphans.sort();
    Ok(orphans)
}

fn write_failure_artifacts(
    page: &'static str,
    expected: &str,
    actual: &str,
) -> Result<GoldenMismatch, GoldenError> {
    let directory = artifact_directory();
    fs::create_dir_all(&directory)
        .map_err(|error| GoldenError::new(format!("create {}: {error}", directory.display())))?;
    let actual_path = directory.join(format!("{page}.actual.golden"));
    fs::write(&actual_path, actual)
        .map_err(|error| GoldenError::new(format!("write {}: {error}", actual_path.display())))?;
    let diff = first_difference(expected, actual);
    let diff_path = directory.join(format!("{page}.diff.txt"));
    fs::write(&diff_path, &diff)
        .map_err(|error| GoldenError::new(format!("write {}: {error}", diff_path.display())))?;
    let summary = diff.lines().next().unwrap_or("golden mismatch").to_owned();
    Ok(GoldenMismatch {
        page,
        actual_path,
        diff_path,
        summary,
    })
}

/// 首个差异及两侧各两行上下文；行内容截断到 240 字符。
fn first_difference(expected: &str, actual: &str) -> String {
    let expected_lines: Vec<&str> = expected.lines().collect();
    let actual_lines: Vec<&str> = actual.lines().collect();
    let mut index = 0;
    while index < expected_lines.len()
        && index < actual_lines.len()
        && expected_lines[index] == actual_lines[index]
    {
        index += 1;
    }
    let mut out = format!(
        "first mismatch at line {} (expected {} lines, actual {} lines)\n",
        index + 1,
        expected_lines.len(),
        actual_lines.len()
    );
    let start = index.saturating_sub(2);
    for line in expected_lines.iter().take(index).skip(start) {
        let _ = writeln!(out, "  {}", clip(line));
    }
    if index < expected_lines.len() {
        let _ = writeln!(out, "- {}", clip(expected_lines[index]));
    } else {
        let _ = writeln!(out, "- <end of expected>");
    }
    if index < actual_lines.len() {
        let _ = writeln!(out, "+ {}", clip(actual_lines[index]));
    } else {
        let _ = writeln!(out, "+ <end of actual>");
    }
    for line in expected_lines
        .iter()
        .take((index + 3).min(expected_lines.len()))
        .skip(index + 1)
    {
        let _ = writeln!(out, "  {}", clip(line));
    }
    out
}

fn clip(line: &str) -> String {
    const LIMIT: usize = 240;
    if line.chars().count() <= LIMIT {
        return line.to_owned();
    }
    let mut clipped: String = line.chars().take(LIMIT).collect();
    clipped.push('…');
    clipped
}

/// 一个页面的黄金文件路径。
pub fn golden_path(page: Page) -> PathBuf {
    golden_directory().join(format!("{}.golden", page.name()))
}

/// 离屏黄金管线的显式错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GoldenError {
    message: String,
}

impl GoldenError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for GoldenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for GoldenError {}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Ltr => "ltr",
        Direction::Rtl => "rtl",
    }
}

fn option(value: Option<&str>) -> &str {
    value.unwrap_or("-")
}

fn project(
    scene: &Scene,
    snapshot: &PresentationSnapshot,
    cell: Cell,
    viewport: Viewport,
) -> String {
    let index = SnapshotIndex::new(snapshot);
    let scale = viewport.scale();
    let mut out = String::new();
    let _ = writeln!(out, "{}", cell.header());
    let _ = writeln!(
        out,
        "viewport width={} height={} scale={}",
        plain(viewport.width()),
        plain(viewport.height()),
        scalar(scale),
    );
    let palette = scene.palette();
    let _ = writeln!(
        out,
        "palette background={} surface={} control={} control-hover={} control-pressed={} text={} text-muted={} text-inverse={} text-disabled={} border={} accent={} accent-hover={} accent-pressed={} danger={} danger-hover={} ring={} ring-border={} selection={} caret={} scrollbar-track={} scrollbar-thumb={}",
        color(palette.background),
        color(palette.surface),
        color(palette.control),
        color(palette.control_hover),
        color(palette.control_pressed),
        color(palette.text),
        color(palette.text_muted),
        color(palette.text_inverse),
        color(palette.text_disabled),
        color(palette.border),
        color(palette.accent),
        color(palette.accent_hover),
        color(palette.accent_pressed),
        color(palette.danger),
        color(palette.danger_hover),
        color(palette.ring),
        color(palette.ring_border),
        color(palette.selection),
        color(palette.caret),
        color(palette.scrollbar_track),
        color(palette.scrollbar_thumb),
    );
    let _ = writeln!(
        out,
        "scroll offset={} max={} content={} caret-visible={}",
        scene.scroll_offset(),
        scene.max_scroll_offset(),
        rect(scene.content_extent(), scale),
        scene.caret_visible(),
    );
    for container in scene.scroll_containers() {
        let _ = writeln!(
            out,
            "container node={} layer={} border={} padding={} content={}x{} offset={},{} max={},{} overflow={},{} scrollbar-width={}",
            container
                .node()
                .map_or_else(|| "-".to_owned(), |node| index.path(node)),
            layer_name(container.layer()),
            rect(container.border_box(), scale),
            rect(container.padding_box(), scale),
            q(container.content_width(), scale),
            q(container.content_height(), scale),
            container.offset().x(),
            container.offset().y(),
            container.max_offset().x(),
            container.max_offset().y(),
            overflow_name(container.overflow_x()),
            overflow_name(container.overflow_y()),
            q(container.scrollbar_width(), scale),
        );
    }
    for bar in scene.scrollbars() {
        let _ = writeln!(
            out,
            "scrollbar container={} axis={:?} track={} thumb={} clip={}",
            bar.container()
                .map_or_else(|| "-".to_owned(), |node| index.path(node)),
            bar.axis(),
            rect(bar.track(), scale),
            rect(bar.thumb(), scale),
            rect(bar.clip(), scale),
        );
    }
    for element in scene.visible_elements() {
        write_element(&mut out, element, &index, scale);
    }
    for pseudo in scene.pseudo_elements() {
        write_pseudo(&mut out, pseudo, &index, scale);
    }
    for decoration in scene.decorations() {
        let _ = writeln!(
            out,
            "decor kind={} node={} rect={}",
            decoration_name(*decoration),
            index.path(decoration.node()),
            rect(decoration.rect(), scale),
        );
    }
    out
}

fn write_element(out: &mut String, element: &SceneElement, index: &SnapshotIndex<'_>, scale: f32) {
    let path = index.path(element.id());
    let snapshot = index.element(element.id());
    let role = snapshot
        .and_then(|element| element.semantics().role())
        .map_or("-", |role| role.name());
    let label = snapshot.and_then(SnapshotElement::label).unwrap_or("-");
    let name = snapshot
        .and_then(|element| element.attr("name"))
        .and_then(|attr| attr.as_text())
        .unwrap_or("-");
    let text_value = snapshot
        .and_then(SnapshotElement::text_value)
        .unwrap_or("-");
    let text = match snapshot {
        Some(element) if matches!(element.tag(), "text" | "button") => escape(&element.text()),
        _ => String::from("-"),
    };
    let _ = writeln!(
        out,
        "node path={} tag={} visual={} layer={} rect={} clip={} content={} paint={} disabled={} focused={} hovered={} pressed={} role={} label={} name={} value={} text={} state={}",
        path,
        element.tag(),
        visual_name(element),
        layer_name(element.layer()),
        rect(element.rect(), scale),
        rect(element.clip(), scale),
        rect(element.content_rect(), scale),
        rect(element.paint_bounds(), scale),
        element.disabled(),
        element.focused(),
        element.hovered(),
        element.pointer_pressed(),
        role,
        escape(label),
        escape(name),
        escape(text_value),
        text,
        states(snapshot),
    );
    write_style(out, element.resolved_style(), scale);
    if let Some(placement) = element.placement() {
        let _ = writeln!(
            out,
            "placement side={:?} align={:?} anchor={} available={}x{} origin={},{} visible={} flipped={} clamped={}",
            placement.side(),
            placement.align(),
            placement
                .anchor_rect()
                .map_or_else(|| String::from("-"), |anchor| rect(anchor, scale)),
            q(placement.available_width(), scale),
            q(placement.available_height(), scale),
            q(placement.transform_origin().x, scale),
            q(placement.transform_origin().y, scale),
            placement.anchor_visible(),
            placement.flipped(),
            placement.clamped(),
        );
    }
    for run in element.text() {
        write_text_run(out, run, scale);
    }
    if let Some(icon) = element.icon() {
        let _ = writeln!(
            out,
            "icon name={} shape={:016x} rect={} mirrored={} stroke={} stroke-width={}",
            escape(name),
            icon_shape_hash(icon.shape()),
            rect(icon.rect(), scale),
            icon.mirrored(),
            q(icon.stroke(), 1.0),
            q(icon.stroke_width(), scale),
        );
    }
    if let Some(image) = element.image() {
        let (width, height, hash) = match image.asset() {
            Some(asset) => (asset.width(), asset.height(), fnv64(asset.pixels())),
            None => (0, 0, 0),
        };
        let _ = writeln!(
            out,
            "image name={} width={} height={} pixels={:016x} placeholder={} content={} rect={} fit={:?} align={:?}/{:?}",
            escape(name),
            width,
            height,
            hash,
            image.is_placeholder(),
            rect(image.content_rect(), scale),
            rect(image.rect(), scale),
            image.fit(),
            image.align_x(),
            image.align_y(),
        );
    }
}

fn write_pseudo(
    out: &mut String,
    pseudo: &PseudoSceneElement,
    index: &SnapshotIndex<'_>,
    scale: f32,
) {
    let slot = match pseudo.slot() {
        PseudoSlot::Before => "before",
        PseudoSlot::After => "after",
    };
    let text = if pseudo.text_content().is_empty() {
        String::from("-")
    } else {
        escape(pseudo.text_content())
    };
    let _ = writeln!(
        out,
        "pseudo owner={} slot={} layer={} rect={} clip={} content={} paint={} text={}",
        index.path(pseudo.owner()),
        slot,
        layer_name(pseudo.layer()),
        rect(pseudo.rect(), scale),
        rect(pseudo.clip(), scale),
        rect(pseudo.content_rect(), scale),
        rect(pseudo.paint_bounds(), scale),
        text,
    );
    write_style(out, pseudo.resolved_style(), scale);
    for run in pseudo.text() {
        write_text_run(out, run, scale);
    }
}

fn states(snapshot: Option<&SnapshotElement>) -> String {
    let Some(element) = snapshot else {
        return String::from("-");
    };
    let semantics = element.semantics();
    let state = |key| semantics.state(key);
    let mut out = String::new();
    for (name, value) in [
        ("checked", state(SnapshotState::Checked)),
        ("pressed", state(SnapshotState::Pressed)),
        ("selected", state(SnapshotState::Selected)),
        ("expanded", state(SnapshotState::Expanded)),
        ("read-only", state(SnapshotState::ReadOnly)),
        ("required", state(SnapshotState::Required)),
        ("invalid", state(SnapshotState::Invalid)),
        ("indeterminate", state(SnapshotState::Indeterminate)),
    ] {
        let value = match value {
            Some(true) => "1",
            Some(false) => "0",
            None => "-",
        };
        let _ = write!(out, "{name}:{value},");
    }
    out.pop();
    out
}

fn write_style(out: &mut String, style: ResolvedStyle, scale: f32) {
    let border_width = match style.border_width() {
        Some(width) => q(width, scale),
        None if style.border_style() == zenui::style::BorderStyle::None => String::from("none"),
        None => String::from("auto"),
    };
    let outline = if style.outline_width() > 0.0 {
        format!(
            "{},{},{},{}:{}",
            q(style.outline_width(), scale),
            q(style.outline_offset(), scale),
            style
                .outline_radius()
                .map_or_else(|| String::from("auto"), |radius| q(radius, scale)),
            style.is_outline_radius_full(),
            color_option(style.outline_color()),
        )
    } else {
        String::from("none")
    };
    let transform = style.transform();
    let transform = if transform.is_identity() {
        String::from("identity")
    } else {
        format!(
            "{},{},{},{},{}",
            q(transform.translate_x(), scale),
            q(transform.translate_y(), scale),
            scalar(transform.scale_x()),
            scalar(transform.scale_y()),
            scalar(transform.rotate_degrees()),
        )
    };
    let _ = writeln!(
        out,
        "style bg={} fg={} border-color={} border-width={} border-style={:?} radius={} radius-full={} opacity={} shadow={} outline={} z={} mirrored={} icon-stroke={} transform={} object={:?}/{}/{}",
        color_option(style.background()),
        color_option(style.text_color()),
        color_option(style.border_color()),
        border_width,
        style.border_style(),
        q(style.radius(), scale),
        style.is_radius_full(),
        scalar(style.opacity()),
        shadow_text(style, scale),
        outline,
        style
            .z_index()
            .map_or_else(|| String::from("-"), |value| value.to_string()),
        style.mirrored(),
        q(style.icon_stroke(), 1.0),
        transform,
        style.object_fit(),
        orientation_name(style.image_align_x()),
        orientation_name(style.image_align_y()),
    );
}

fn shadow_text(style: ResolvedStyle, scale: f32) -> String {
    let Some(shadow) = style.shadow() else {
        return String::from("none");
    };
    format!(
        "{},{},{},{}:{}",
        q(shadow.offset_x(), scale),
        q(shadow.offset_y(), scale),
        q(shadow.blur(), scale),
        q(shadow.spread(), scale),
        color(shadow.color()),
    )
}

fn write_text_run(out: &mut String, run: &TextRun, scale: f32) {
    let font = run.font();
    let _ = write!(
        out,
        "text font={}/{}/{:016x} size={} baseline={} coords={:?} glyphs=",
        font.data.len(),
        font.index,
        font_hash(font),
        q(run.font_size(), scale),
        q(run.baseline(), scale),
        run.normalized_coords(),
    );
    for glyph in run.glyphs() {
        let _ = write!(
            out,
            "{}@{},{},{};",
            glyph.id,
            q(glyph.x, scale),
            q(glyph.y, scale),
            q(glyph.advance, scale),
        );
    }
    out.push('\n');
}

fn font_hash(font: &FontData) -> u64 {
    fnv64(font.data.data())
}

fn visual_name(element: &SceneElement) -> &'static str {
    match element.visual() {
        zenui_render::Visual::Container => "container",
        zenui_render::Visual::Text => "text",
        zenui_render::Visual::Button { pressed: true } => "button-pressed",
        zenui_render::Visual::Button { pressed: false } => "button",
        zenui_render::Visual::Checkbox { checked: true } => "checkbox-checked",
        zenui_render::Visual::Checkbox { checked: false } => "checkbox",
        zenui_render::Visual::TextInput => "text-input",
        zenui_render::Visual::Icon => "icon",
        zenui_render::Visual::Image => "image",
    }
}

fn layer_name(layer: SceneLayer) -> &'static str {
    match layer {
        SceneLayer::Content => "content",
        SceneLayer::Overlay => "overlay",
    }
}

fn decoration_name(decoration: Decoration) -> &'static str {
    match decoration.kind() {
        zenui_render::DecorationKind::Caret => "caret",
        zenui_render::DecorationKind::Selection => "selection",
        zenui_render::DecorationKind::PreeditUnderline => "preedit-underline",
        zenui_render::DecorationKind::AccessKey => "access-key",
        zenui_render::DecorationKind::Underline => "underline",
        zenui_render::DecorationKind::Overline => "overline",
        zenui_render::DecorationKind::Strikethrough => "strikethrough",
    }
}

fn orientation_name(value: impl std::fmt::Debug) -> String {
    format!("{value:?}").to_lowercase()
}

fn overflow_name(value: zenui::style::Overflow) -> &'static str {
    match value {
        zenui::style::Overflow::Visible => "visible",
        zenui::style::Overflow::Hidden => "hidden",
        zenui::style::Overflow::Clip => "clip",
        zenui::style::Overflow::Scroll => "scroll",
        zenui::style::Overflow::Auto => "auto",
    }
}

fn color_option(value: Option<Color>) -> String {
    value.map_or_else(
        || String::from("-"),
        |value| match value {
            Color::Literal(rgba) => color(rgba),
            Color::Token(token) => format!("token:{}", token.name()),
            Color::TokenAlpha(token, percent) => format!("token:{}/{percent}", token.name()),
        },
    )
}

fn color(rgba: [u8; 4]) -> String {
    format!(
        "#{:02x}{:02x}{:02x}{:02x}",
        rgba[0], rgba[1], rgba[2], rgba[3]
    )
}

fn rect(rect: Rect, scale: f32) -> String {
    format!(
        "{},{},{},{}",
        q(rect.x, scale),
        q(rect.y, scale),
        q(rect.width, scale),
        q(rect.height, scale),
    )
}

/// 物理坐标按 1/4 逻辑像素量化。
fn q(value: f32, scale: f32) -> String {
    if !value.is_finite() {
        return String::from("nan");
    }
    let quantized = (f64::from(value) * f64::from(scale) * 4.0).round() as i64;
    quantized.to_string()
}

/// 比例按 1/1000 量化。
fn scalar(value: f32) -> String {
    if !value.is_finite() {
        return String::from("nan");
    }
    let quantized = (f64::from(value) * 1000.0).round() as i64;
    quantized.to_string()
}

/// 未量化的逻辑值；用于已经固定的小整数（视口尺寸）。
fn plain(value: f32) -> String {
    if !value.is_finite() {
        return String::from("nan");
    }
    let mut text = format!("{value:.3}");
    while text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    text
}

fn escape(text: &str) -> String {
    if text.is_empty() {
        return String::from("-");
    }
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            character if character.is_control() => {
                let _ = write!(out, "\\u{{{:x}}}", u32::from(character));
            }
            character => out.push(character),
        }
    }
    out
}

fn fnv64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn icon_shape_hash(shape: &IconShape) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut write = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for path in shape.paths() {
        write(&[u8::from(path.is_filled())]);
        for command in path.commands() {
            match command {
                zenui_render::IconCommand::MoveTo(point) => {
                    write(&[0]);
                    write(&point.x().to_bits().to_le_bytes());
                    write(&point.y().to_bits().to_le_bytes());
                }
                zenui_render::IconCommand::LineTo(point) => {
                    write(&[1]);
                    write(&point.x().to_bits().to_le_bytes());
                    write(&point.y().to_bits().to_le_bytes());
                }
                zenui_render::IconCommand::QuadTo { control, to } => {
                    write(&[2]);
                    write(&control.x().to_bits().to_le_bytes());
                    write(&control.y().to_bits().to_le_bytes());
                    write(&to.x().to_bits().to_le_bytes());
                    write(&to.y().to_bits().to_le_bytes());
                }
                zenui_render::IconCommand::CubicTo {
                    control1,
                    control2,
                    to,
                } => {
                    write(&[3]);
                    write(&control1.x().to_bits().to_le_bytes());
                    write(&control1.y().to_bits().to_le_bytes());
                    write(&control2.x().to_bits().to_le_bytes());
                    write(&control2.y().to_bits().to_le_bytes());
                    write(&to.x().to_bits().to_le_bytes());
                    write(&to.y().to_bits().to_le_bytes());
                }
                zenui_render::IconCommand::Close => write(&[4]),
            }
        }
        write(&[0xff]);
    }
    hash
}

struct SnapshotIndex<'a> {
    paths: HashMap<NodeId, String>,
    elements: HashMap<NodeId, &'a SnapshotElement>,
}

impl<'a> SnapshotIndex<'a> {
    fn new(snapshot: &'a PresentationSnapshot) -> Self {
        fn walk<'a>(element: &'a SnapshotElement, parent: &str, index: &mut SnapshotIndex<'a>) {
            for (position, child) in element.children().enumerate() {
                let path = format!("{parent}/{position}");
                if let SnapshotNode::Element(child) = child {
                    index.paths.insert(child.id(), path.clone());
                    index.elements.insert(child.id(), child);
                    walk(child, &path, index);
                }
            }
        }
        let mut index = SnapshotIndex {
            paths: HashMap::new(),
            elements: HashMap::new(),
        };
        for (position, root) in snapshot.roots().iter().enumerate() {
            if let SnapshotNode::Element(element) = root {
                let path = position.to_string();
                index.paths.insert(element.id(), path.clone());
                index.elements.insert(element.id(), element);
                walk(element, &path, &mut index);
            }
        }
        index
    }

    fn path(&self, node: NodeId) -> String {
        self.paths
            .get(&node)
            .cloned()
            .unwrap_or_else(|| String::from("?"))
    }

    fn element(&self, node: NodeId) -> Option<&'a SnapshotElement> {
        self.elements.get(&node).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_difference_reports_the_changed_line_and_context() {
        let diff = first_difference("a\nb\nc\nd\n", "a\nB\nc\nd\n");
        assert!(diff.starts_with("first mismatch at line 2"), "{diff}");
        assert!(diff.contains("- b"), "{diff}");
        assert!(diff.contains("+ B"), "{diff}");
    }

    #[test]
    fn quantization_absorbs_sub_quarter_values() {
        assert_eq!(q(1.02, 1.0), q(1.0, 1.0));
        assert_ne!(q(1.3, 1.0), q(1.0, 1.0));
        assert_eq!(scalar(0.5), "500");
        assert_eq!(plain(960.0), "960");
        assert_eq!(plain(1.5), "1.5");
    }

    #[test]
    fn cell_headers_are_distinct_and_ordered() {
        let headers: Vec<String> = all_cells().iter().map(|cell| cell.header()).collect();
        let unique: std::collections::BTreeSet<&String> = headers.iter().collect();
        assert_eq!(unique.len(), headers.len());
        assert_eq!(headers.len(), 100);
    }
}
