//! 宿主侧测试状态与 fake。
//!
//! 测试宿主只保存呈现环境与宿主能力替身；窗口、树、焦点与编辑状态仍由
//! [`zenui::Runtime`] 唯一拥有。

use std::collections::BTreeMap;

use zenui::WindowCtx;
use zenui::presentation::NodeId;
use zenui_host::{ClipboardError, ClipboardProvider, SystemPreferences};
use zenui_render::{
    AccessibilitySnapshot, Direction, HoverConvergence, HoverOscillationDiagnostic, IconRegistry,
    ImageRegistry, InteractionPaths, Point, Scene, SceneCache, SceneKey, ScrollOffset,
    SmoothScrollTracker, Viewport,
};

/// 测试宿主。
///
/// `TestHost` 不持有 `Runtime`，可以单独构造、替换或供真实应用复用。
#[derive(Default)]
pub struct TestHost {
    clipboard: MemoryClipboard,
    preferences: SystemPreferences,
    direction: Direction,
    icons: IconRegistry,
    images: ImageRegistry,
    trees: BTreeMap<TreeId, TreeHostState>,
}

/// 测试宿主索引的一棵树；窗口按 activation 区分重开。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TreeId {
    Root,
    Window { key: &'static str, activation: u32 },
}

impl TreeId {
    pub(crate) const fn root() -> Self {
        Self::Root
    }

    pub(crate) const fn window(window: WindowCtx) -> Self {
        Self::Window {
            key: window.key(),
            activation: window.activation(),
        }
    }
}

/// 每棵树的宿主呈现状态；场景、缓存键与保留布局一起保存，读断言不重复构建。
pub(crate) struct TreeHostState {
    /// 按树保留的布局与文本缓存；随树状态一起释放。
    pub(crate) scene_cache: Option<SceneCache>,
    pub(crate) viewport: Viewport,
    pub(crate) scroll: i32,
    /// 元素滚动容器的呈现偏移；与真实宿主一样按 NodeId 持久，不进入快照。
    pub(crate) container_offsets: BTreeMap<NodeId, ScrollOffset>,
    /// `scroll-behavior: smooth` 的确定性平滑滚动追踪器；随 `advance_motion` 推进。
    pub(crate) smooth_scroll: SmoothScrollTracker,
    /// 本帧待在 `scene_for` 后派发给 runtime 的元素滚动事件 `(node, emit_scroll, emit_scrollend)`。
    pub(crate) pending_scroll_events: Vec<(NodeId, bool, bool)>,
    /// 指针瞬态与交互路径（hover / press / focus），与真实窗口宿主保持同一契约。
    pub(crate) pointer: Option<Point>,
    pub(crate) hovered: Option<NodeId>,
    pub(crate) pressed: Option<NodeId>,
    pub(crate) interaction: InteractionPaths,
    pub(crate) last_focus_visible: bool,
    pub(crate) hover_convergence: HoverConvergence,
    pub(crate) hover_diagnostics: Vec<HoverOscillationDiagnostic>,
    pub(crate) env_generation: u64,
    pub(crate) scene: Option<Scene>,
    pub(crate) scene_key: Option<SceneKey>,
    pub(crate) a11y: Option<AccessibilitySnapshot>,
    pub(crate) a11y_key: Option<SceneKey>,
}

impl TestHost {
    /// 创建一个内存剪贴板、默认系统偏好的测试宿主。
    pub fn new() -> Self {
        Self::default()
    }

    /// 丢弃一棵树的场景、无障碍投影与 overlay 退出记录。
    ///
    /// 隐藏窗口不再调度帧；保留旧场景会让事实取样或重新显示看到已经逻辑
    /// 关闭的子树。下一次读取按当前已提交快照完整重建。
    pub(crate) fn clear_tree_visuals(&mut self, id: TreeId) {
        if let Some(state) = self.trees.get_mut(&id) {
            state.pointer = None;
            state.hovered = None;
            state.pressed = None;
            state.interaction = InteractionPaths::default();
            state.hover_convergence.reset();
            state.hover_diagnostics.clear();
            state.scene = None;
            state.scene_key = None;
            state.a11y = None;
            state.a11y_key = None;
            state.smooth_scroll.clear();
            state.pending_scroll_events.clear();
            if let Some(cache) = state.scene_cache.as_mut() {
                cache.clear_overlay_animations();
            }
        }
    }

    /// 内存剪贴板。
    pub fn clipboard(&self) -> &MemoryClipboard {
        &self.clipboard
    }

    /// 可变内存剪贴板；用于预置文本或注入下一次失败。
    pub fn clipboard_mut(&mut self) -> &mut MemoryClipboard {
        &mut self.clipboard
    }

    /// 当前测试偏好。
    pub const fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    /// 替换测试偏好；场景环境读取它，但不推进树 revision。
    pub fn set_preferences(&mut self, preferences: SystemPreferences) {
        self.preferences = preferences;
        for state in self.trees.values_mut() {
            state.env_generation += 1;
        }
    }

    /// 便捷开关强制颜色模式（`@media (forced-colors: active)`），保留其余偏好不变。
    pub fn set_forced_colors(&mut self, forced_colors: bool) {
        self.set_preferences(self.preferences.with_forced_colors(forced_colors));
    }

    /// 当前测试宿主登记的自定义图标；默认没有。
    ///
    /// 场景用它解析 `icon` 元素的 `name` 与同名 `glyph` 覆盖；未覆盖的 `zenui::icons::*` 常量字形直接解析。
    pub const fn icons(&self) -> &IconRegistry {
        &self.icons
    }

    /// 替换自定义图标登记表；场景环境读取它，并推进所有树的环境代际。
    pub fn set_icons(&mut self, icons: IconRegistry) {
        self.icons = icons;
        for state in self.trees.values_mut() {
            state.env_generation += 1;
        }
    }

    /// 当前测试宿主登记的图像；默认没有。
    ///
    /// 场景用它解析 `image` 元素的 `name`。没有注册表时命名图像是构建错误。
    pub const fn images(&self) -> &ImageRegistry {
        &self.images
    }

    /// 替换图像登记表；场景环境读取它，并推进所有树的环境代际。
    pub fn set_images(&mut self, images: ImageRegistry) {
        self.images = images;
        for state in self.trees.values_mut() {
            state.env_generation += 1;
        }
    }

    /// 当前测试宿主使用的界面方向；默认 LTR。
    pub const fn direction(&self) -> Direction {
        self.direction
    }

    /// 替换界面方向；场景环境读取它，但不推进树 revision。
    ///
    /// 方向变化推进每个已建树的场景环境代际，下一次读取场景时重建，与真实
    /// 宿主的窗口环境保持同一契约。
    pub fn set_direction(&mut self, direction: Direction) {
        if self.direction == direction {
            return;
        }
        self.direction = direction;
        for state in self.trees.values_mut() {
            state.env_generation += 1;
        }
    }

    pub(crate) fn ensure_tree(&mut self, id: TreeId, width: u32, height: u32) {
        self.trees.entry(id).or_insert_with(|| TreeHostState {
            scene_cache: None,
            viewport: Viewport::new(width as f32, height as f32, 1.0)
                .unwrap_or_else(|_| Viewport::new(1.0, 1.0, 1.0).expect("valid fallback viewport")),
            scroll: 0,
            container_offsets: BTreeMap::new(),
            smooth_scroll: SmoothScrollTracker::new(),
            pending_scroll_events: Vec::new(),
            pointer: None,
            hovered: None,
            pressed: None,
            interaction: InteractionPaths::default(),
            last_focus_visible: false,
            hover_convergence: HoverConvergence::new(),
            hover_diagnostics: Vec::new(),
            env_generation: 0,
            scene: None,
            scene_key: None,
            a11y: None,
            a11y_key: None,
        });
    }

    pub(crate) fn tree(&self, id: TreeId) -> Option<&TreeHostState> {
        self.trees.get(&id)
    }

    pub(crate) fn tree_state(&mut self, id: TreeId) -> &mut TreeHostState {
        self.trees.entry(id).or_insert_with(|| TreeHostState {
            scene_cache: None,
            viewport: Viewport::new(1.0, 1.0, 1.0).expect("valid fallback viewport"),
            scroll: 0,
            container_offsets: BTreeMap::new(),
            smooth_scroll: SmoothScrollTracker::new(),
            pending_scroll_events: Vec::new(),
            pointer: None,
            hovered: None,
            pressed: None,
            interaction: InteractionPaths::default(),
            last_focus_visible: false,
            hover_convergence: HoverConvergence::new(),
            hover_diagnostics: Vec::new(),
            env_generation: 0,
            scene: None,
            scene_key: None,
            a11y: None,
            a11y_key: None,
        })
    }
}

/// 只存在内存中的剪贴板，默认没有文本。
///
/// 读写失败按真实宿主的约定返回错误；`TestWindow` 的复制/剪切/粘贴把错误
/// 原样交给调用方，不修改模型或编辑历史。
#[derive(Debug, Default)]
pub struct MemoryClipboard {
    text: Option<String>,
    fail_read: bool,
    fail_write: bool,
}

impl MemoryClipboard {
    /// 预置剪贴板文本；`None` 表示没有文本。
    pub fn set_text(&mut self, text: Option<&str>) {
        self.text = text.map(ToOwned::to_owned);
    }

    /// 当前内存文本。
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// 让下一次读取返回错误；错误只消费一次。
    pub fn fail_next_read(&mut self) {
        self.fail_read = true;
    }

    /// 让下一次写入返回错误；错误只消费一次，旧文本保留。
    pub fn fail_next_write(&mut self) {
        self.fail_write = true;
    }
}

impl ClipboardProvider for MemoryClipboard {
    fn read_text(&mut self) -> Result<Option<String>, ClipboardError> {
        if std::mem::take(&mut self.fail_read) {
            return Err(ClipboardError::new("injected clipboard read failure"));
        }
        Ok(self.text.clone())
    }

    fn write_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        if std::mem::take(&mut self.fail_write) {
            return Err(ClipboardError::new("injected clipboard write failure"));
        }
        self.text = Some(text.to_owned());
        Ok(())
    }
}
