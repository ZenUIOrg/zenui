//! 场景的交互环境与逐帧命中路径。
//!
//! [`SceneEnv`] 是宿主拥有的呈现环境（指针瞬态、滚动偏移、文本缩放、高对比度
//! 与减少动态）；
//! [`InteractionPaths`] 把最深命中节点到根的路径带进样式条件。两者都不进入快照。

use std::sync::Arc;

use zenui_presentation::NodeId;
use zenui_style::Direction;
use zenui_style::theme::Theme;

use crate::icon::IconRegistry;
use crate::image::ImageRegistry;

use super::scroll::ScrollOffset;

/// 宿主拥有的呈现环境；不属于 presentation snapshot。
///
/// `Default` 表示没有指针、指针输入方式，滚动偏移为 0，文本缩放 100%，
/// 方向为 LTR，没有 overlay 根：hover、active 与 drag-over 都不命中，主题为
/// 浅色外观。滚动偏移是每个窗口 activation 持续的呈现状态，不随指针瞬态
/// 清除。文本缩放只影响文本与由字号派生的几何，不改变显示 DPI。方向是
/// 窗口/应用级环境输入：它决定 flex 行、start/end 对齐、文本起始对齐、
/// 滚动条侧与锚点逻辑侧，不是每个组件的可选参数。主题既提供 class token 的
/// 解析值，也派生场景绘制调色板；它不驱动 `dark:` 条件，后者仍读取快照
/// 外观。overlay 根是窗口级层叠输入：被标记的整棵子树绘制在页面内容之后、
/// 命中在页面内容之前，但在逻辑树中的位置与辅助功能顺序不变。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneEnv {
    hovered: Option<NodeId>,
    pressed: Option<NodeId>,
    drag_over: Option<NodeId>,
    focus_visible: bool,
    access_keys_visible: bool,
    /// 宿主窗口是否处于前台激活状态；失焦时隐藏光标并将聚焦选区降为低对比度背景。
    window_active: bool,
    /// 系统或测试配置的光标逻辑宽度（以 0.1px 为步进整数存储以保持 `Eq`，默认 10 = `1.0px`）。
    caret_width_tenths: u16,
    scroll_offset: i32,
    scroll_offsets: Arc<[(NodeId, ScrollOffset)]>,
    text_scale_percent: u16,
    high_contrast: bool,
    forced_colors: bool,
    system_colors: Option<zenui_style::cascade::SystemColorPalette>,
    reduced_motion: bool,
    env_generation: u64,
    overlay_roots: Arc<[NodeId]>,
    direction: Direction,
    theme: Theme,
    /// 自定义图标登记表按引用共享：宿主每帧构造环境时不复制条目。
    icons: Arc<IconRegistry>,
    /// 应用提供的图像登记表；与图标一样按引用共享。
    images: Arc<ImageRegistry>,
}

impl Default for SceneEnv {
    fn default() -> Self {
        Self {
            hovered: None,
            pressed: None,
            drag_over: None,
            focus_visible: false,
            access_keys_visible: false,
            window_active: true,
            caret_width_tenths: 10,
            scroll_offset: 0,
            scroll_offsets: Arc::default(),
            text_scale_percent: 100,
            high_contrast: false,
            forced_colors: false,
            system_colors: None,
            reduced_motion: false,
            env_generation: 0,
            overlay_roots: Arc::default(),
            direction: Direction::Ltr,
            theme: Theme::light(),
            icons: Arc::new(IconRegistry::new()),
            images: Arc::new(ImageRegistry::new()),
        }
    }
}

impl SceneEnv {
    /// 直接以指定主题构造呈现环境，避免热路径先构造再丢弃一份默认 `Theme::light()`。
    pub fn with_base_theme(theme: Theme) -> Self {
        Self {
            hovered: None,
            pressed: None,
            drag_over: None,
            focus_visible: false,
            access_keys_visible: false,
            window_active: true,
            caret_width_tenths: 10,
            scroll_offset: 0,
            scroll_offsets: Arc::default(),
            text_scale_percent: 100,
            high_contrast: false,
            forced_colors: false,
            system_colors: None,
            reduced_motion: false,
            env_generation: 0,
            overlay_roots: Arc::default(),
            direction: Direction::Ltr,
            theme,
            icons: Arc::new(IconRegistry::new()),
            images: Arc::new(ImageRegistry::new()),
        }
    }

    /// 命中测试的最上层元素；容器也可以被命中，只有控件会使用它。
    pub const fn with_hovered(mut self, node: Option<NodeId>) -> Self {
        self.hovered = node;
        self
    }

    /// 指针当前按住的节点。
    pub const fn with_pressed(mut self, node: Option<NodeId>) -> Self {
        self.pressed = node;
        self
    }

    /// 当前拖放目标节点；`drag-over:` 条件只对它本身成立。
    pub const fn with_drag_over(mut self, node: Option<NodeId>) -> Self {
        self.drag_over = node;
        self
    }

    /// 焦点是否来自键盘输入。
    pub const fn with_focus_visible(mut self, focus_visible: bool) -> Self {
        self.focus_visible = focus_visible;
        self
    }

    /// Alt 是否按住；为真时带 `access-key` 的元素给自己的助记符字符画下划线。
    ///
    /// 这是宿主输入瞬态，与焦点 modality 一样不进入快照或应用状态；场景
    /// 只在构建时读取它，节点几何、命中与 UIA 不受影响。
    pub const fn with_access_keys_visible(mut self, visible: bool) -> Self {
        self.access_keys_visible = visible;
        self
    }

    /// 宿主窗口是否处于前台激活状态；后台窗口隐藏插入光标并柔化聚焦选区高亮。
    pub const fn with_window_active(mut self, active: bool) -> Self {
        self.window_active = active;
        self
    }

    /// 宿主窗口是否处于前台激活状态（默认 `true`）。
    pub const fn window_active(&self) -> bool {
        self.window_active
    }

    /// 文本插入光标的逻辑像素宽度（默认 `1.0`，夹取到 `1.0..=20.0`；Windows 宿主来自 `SPI_GETCARETWIDTH`）。
    pub fn with_caret_width(mut self, width: f32) -> Self {
        let clamped = if width.is_finite() {
            width.clamp(1.0, 20.0)
        } else {
            1.0
        };
        self.caret_width_tenths = (clamped * 10.0).round() as u16;
        self
    }

    /// 文本插入光标的逻辑像素宽度（`1.0..=20.0`）。
    pub fn caret_width(&self) -> f32 {
        f32::from(self.caret_width_tenths) / 10.0
    }

    /// 内部精确等价比较键（0.1px 整数步进）。
    pub(super) const fn caret_width_tenths(&self) -> u16 {
        self.caret_width_tenths
    }

    /// 宿主请求的逻辑像素滚动偏移；正值让内容向上移动。
    ///
    /// 场景构建时把它夹到 `[0, max_scroll_offset]`，并通过
    /// [`super::Scene::scroll_offset`] 报告实际采用的值。
    pub const fn with_scroll_offset(mut self, offset: i32) -> Self {
        self.scroll_offset = offset;
        self
    }

    /// 元素滚动容器的宿主偏移；每个 NodeId 至多一项，重复项由宿主避免。
    ///
    /// 场景构建时逐容器夹到内容范围，并通过 [`super::Scene::scroll_containers`]
    /// 报告实际偏移。偏移是呈现环境，不进入快照、不改变 Node ID；不在表中的
    /// 容器按零偏移处理。窗口根的整页偏移仍由 [`SceneEnv::with_scroll_offset`]
    /// 表达。
    pub fn with_scroll_offsets(
        mut self,
        offsets: impl Into<Arc<[(NodeId, ScrollOffset)]>>,
    ) -> Self {
        self.scroll_offsets = offsets.into();
        self
    }

    /// 元素容器的宿主偏移；顺序与宿主给出的顺序一致。
    pub fn scroll_offsets(&self) -> &[(NodeId, ScrollOffset)] {
        &self.scroll_offsets
    }

    /// Alt 助记符下划线是否可见。
    pub const fn access_keys_visible(&self) -> bool {
        self.access_keys_visible
    }

    /// 元素容器偏移的查找表；重复 NodeId 时后出现的项胜出。
    pub(super) fn scroll_offset_map(&self) -> std::collections::HashMap<NodeId, ScrollOffset> {
        self.scroll_offsets
            .iter()
            .map(|(node, offset)| (*node, *offset))
            .collect()
    }

    /// 界面方向；窗口/应用级环境输入，不进入快照或应用状态。
    ///
    /// 方向变化改变布局输入：宿主应同时推进环境代际，让场景缓存失效。
    /// 场景重建按新方向解析全部样式，LTR 与 RTL 不共享保留布局。
    pub const fn with_direction(mut self, direction: Direction) -> Self {
        self.direction = direction;
        self
    }

    /// 辅助功能文本缩放百分比；有效范围 100–225，越界值回退到 100。
    ///
    /// 缩放改变字号、行高与 `em` 解析，进而改变测量、caret/selection 几何、
    /// 命中与滚动范围；固定 `px` 长度仍是逻辑像素。
    pub const fn with_text_scale_percent(mut self, percent: u16) -> Self {
        self.text_scale_percent = match percent {
            100..=225 => percent,
            _ => 100,
        };
        self
    }

    /// class token 与绘制调色板共同使用的主题；宿主驱动的 light/dark/高对比度
    /// 取值集合。高对比度覆盖只替换这份主题，不修改应用状态。
    pub fn with_theme(mut self, theme: Theme) -> Self {
        self.theme = theme;
        self
    }

    /// 提升到窗口 overlay 层的根元素；整棵子树随根进入该层。
    ///
    /// 这些元素仍在快照的逻辑树中，布局、Node ID 与辅助功能顺序不变，只有
    /// 绘制与命中顺序被提升。overlay 根按 `z-index` 与快照逻辑顺序排列，
    /// 已提升根内部的嵌套标记不再单独提升；页面内容层的 z 值不会越过层
    /// 边界。`overlay` intrinsic 不需要这里的标记：它们总是进入 overlay 层，
    /// 并由锚点放置决定矩形；本入口保留给手工快照、探针与没有 intrinsic
    /// 的页面级提升。根集合是环境输入，变化时宿主应与其它环境变化一样推进
    /// [`SceneEnv::with_env_generation`]。
    pub fn with_overlay_roots(mut self, roots: impl Into<Arc<[NodeId]>>) -> Self {
        self.overlay_roots = roots.into();
        self
    }

    /// 提升到窗口 overlay 层的根元素。
    pub fn overlay_roots(&self) -> &[NodeId] {
        &self.overlay_roots
    }

    /// 当前悬停的节点。
    pub const fn hovered(&self) -> Option<NodeId> {
        self.hovered
    }

    /// 当前按住的节点。
    pub const fn pressed(&self) -> Option<NodeId> {
        self.pressed
    }

    /// 当前拖放目标节点。
    pub const fn drag_over(&self) -> Option<NodeId> {
        self.drag_over
    }

    /// 焦点是否来自键盘输入。
    pub const fn focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// 宿主请求的滚动偏移；场景构建前可能超出内容范围。
    pub const fn scroll_offset(&self) -> i32 {
        self.scroll_offset
    }

    /// 界面方向；默认 LTR。
    pub const fn direction(&self) -> Direction {
        self.direction
    }

    /// 辅助功能文本缩放百分比。
    pub const fn text_scale_percent(&self) -> u16 {
        self.text_scale_percent
    }

    /// 系统高对比度开关；不进入快照。宿主用高对比度 `theme` 表达覆盖颜色，
    /// 该标志保留为宿主状态供后端查询。
    pub const fn with_high_contrast(mut self, high_contrast: bool) -> Self {
        self.high_contrast = high_contrast;
        self
    }

    /// 本窗口的系统高对比度状态。
    pub const fn high_contrast(&self) -> bool {
        self.high_contrast
    }

    /// 系统是否启用强制颜色模式（`@media (forced-colors: active)`）。
    pub const fn with_forced_colors(mut self, forced_colors: bool) -> Self {
        self.forced_colors = forced_colors;
        self
    }

    /// 本窗口的强制颜色模式开关。
    pub const fn forced_colors(&self) -> bool {
        self.forced_colors
    }

    /// 覆盖级联系统色板（例如 Windows 高对比度下从 `GetSysColor` 采样的真实系统颜色）。
    pub const fn with_system_colors(
        mut self,
        palette: zenui_style::cascade::SystemColorPalette,
    ) -> Self {
        self.system_colors = Some(palette);
        self
    }

    /// 显式设置的系统色板；未设置时级联按外观选择亮/暗默认系统色板。
    pub const fn system_colors(&self) -> Option<zenui_style::cascade::SystemColorPalette> {
        self.system_colors
    }

    /// 系统是否要求减少动态效果（prefers-reduced-motion）。
    ///
    /// 开启时场景跳过全部 paint 过渡与 overlay 进出场，直接使用最终值；
    /// 组件的最终状态不变。
    pub const fn with_reduced_motion(mut self, reduced: bool) -> Self {
        self.reduced_motion = reduced;
        self
    }

    /// 本窗口的减少动态效果偏好。
    pub const fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    /// 每个窗口独立的环境代际；系统偏好、DPI、滚动或焦点 modality 变化时
    /// 由宿主递增。它不是树 revision，也不进入快照。
    pub const fn with_env_generation(mut self, generation: u64) -> Self {
        self.env_generation = generation;
        self
    }

    /// 本窗口的环境代际。
    pub const fn env_generation(&self) -> u64 {
        self.env_generation
    }

    /// class token 与绘制调色板共同使用的主题。
    pub const fn theme(&self) -> &Theme {
        &self.theme
    }

    /// `icon` 元素解析名称时使用的自定义图标登记表。
    ///
    /// 登记项优先于内建字形；解析顺序与未知名称错误见
    /// [`IconRegistry::resolve`]。登记表是环境输入：替换它时宿主应像主题
    /// 变化一样推进 [`SceneEnv::with_env_generation`]，让场景缓存失效。
    pub fn with_icons(mut self, icons: impl Into<Arc<IconRegistry>>) -> Self {
        self.icons = icons.into();
        self
    }

    /// 当前环境的自定义图标登记表。
    pub fn icons(&self) -> &IconRegistry {
        self.icons.as_ref()
    }

    /// `image` 元素解析 `name` 时使用的图像登记表。
    ///
    /// 登记表是环境输入：替换它时宿主应像主题变化一样推进
    /// [`SceneEnv::with_env_generation`]，让场景缓存失效。
    pub fn with_images(mut self, images: impl Into<Arc<ImageRegistry>>) -> Self {
        self.images = images.into();
        self
    }

    /// 当前环境的图像登记表。
    pub fn images(&self) -> &ImageRegistry {
        self.images.as_ref()
    }
}

/// 逐帧交互路径：最深命中节点 → 根。
///
/// `hover:`/`active:` 条件对路径内任意元素成立，因此整行 hover 不需要给
/// 每个子节点声明样式。路径不进入快照或响应式图；`generation` 在路径变化时
/// 由宿主递增，与快照 revision 和环境代际一起构成场景缓存键。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InteractionPaths {
    hover_path: Arc<[NodeId]>,
    press_path: Arc<[NodeId]>,
    focus_path: Arc<[NodeId]>,
    generation: u64,
}

impl InteractionPaths {
    /// 由三条“最深节点 → 根”的路径构造；`generation` 由宿主维护。
    pub fn new(
        hover_path: impl Into<Arc<[NodeId]>>,
        press_path: impl Into<Arc<[NodeId]>>,
        focus_path: impl Into<Arc<[NodeId]>>,
        generation: u64,
    ) -> Self {
        Self {
            hover_path: hover_path.into(),
            press_path: press_path.into(),
            focus_path: focus_path.into(),
            generation,
        }
    }

    /// 推进路径代际；路径内容不变时用于让缓存键失效。
    pub const fn with_generation(mut self, generation: u64) -> Self {
        self.generation = generation;
        self
    }

    /// 最深命中节点到根的路径；空表示没有 hover。
    pub fn hover_path(&self) -> &[NodeId] {
        &self.hover_path
    }

    /// press 目标到根的路径；空表示没有 press。
    pub fn press_path(&self) -> &[NodeId] {
        &self.press_path
    }

    /// 焦点节点到根的路径；空表示没有焦点。
    pub fn focus_path(&self) -> &[NodeId] {
        &self.focus_path
    }

    /// 最深命中节点，驱动内建 hover 视觉。
    pub fn hovered(&self) -> Option<NodeId> {
        self.hover_path.first().copied()
    }

    /// press 目标，驱动内建按下视觉。
    pub fn pressed(&self) -> Option<NodeId> {
        self.press_path.first().copied()
    }

    /// 焦点节点。
    pub fn focused(&self) -> Option<NodeId> {
        self.focus_path.first().copied()
    }

    /// 路径代际；路径内容变化时由宿主递增。
    pub const fn generation(&self) -> u64 {
        self.generation
    }
}

/// hover 条件是否命中该元素：路径非空时对路径内任意元素成立。
pub(super) fn hovered_path_contains(env: &SceneEnv, paths: &InteractionPaths, id: NodeId) -> bool {
    if paths.hover_path().is_empty() {
        env.hovered() == Some(id)
    } else {
        paths.hover_path().contains(&id)
    }
}

/// active 条件是否命中该元素：路径非空时对路径内任意元素成立。
pub(super) fn press_path_contains(env: &SceneEnv, paths: &InteractionPaths, id: NodeId) -> bool {
    if paths.press_path().is_empty() {
        env.pressed() == Some(id)
    } else {
        paths.press_path().contains(&id)
    }
}

/// 生效的单个 hover 目标（路径非空时优先取路径头，与 `hovered_self` 单源一致）。
pub(super) fn effective_hovered(env: &SceneEnv, paths: &InteractionPaths) -> Option<NodeId> {
    if paths.hover_path().is_empty() {
        env.hovered()
    } else {
        paths.hovered()
    }
}

/// 生效的单个 press 目标（路径非空时优先取路径头，与 `pressed_self` 单源一致）。
pub(super) fn effective_pressed(env: &SceneEnv, paths: &InteractionPaths) -> Option<NodeId> {
    if paths.press_path().is_empty() {
        env.pressed()
    } else {
        paths.pressed()
    }
}

/// 内建 hover 视觉只落在最深命中节点。
pub(super) fn hovered_self(env: &SceneEnv, paths: &InteractionPaths, id: NodeId) -> bool {
    effective_hovered(env, paths) == Some(id)
}

/// 内建按下视觉只落在 press 目标本身。
pub(super) fn pressed_self(env: &SceneEnv, paths: &InteractionPaths, id: NodeId) -> bool {
    effective_pressed(env, paths) == Some(id)
}
