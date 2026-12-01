//! GPU 渲染层：把 [`Scene`] 通过 `vello_gpu`/wgpu 画进任意 [`TextureView`]。
//!
//! 场景几何是逻辑像素；渲染时按 `Scene::viewport().scale()` 变换成物理像素。
//! 目标视图的格式与尺寸由 [`RenderTargetConfig`] 声明，视图必须匹配。绘制
//! 颜色来自场景携带的主题派生调色板（[`Scene::palette`]），渲染器不保存
//! 第二份调色板。

use std::error::Error;
use std::fmt;

use vello_gpu::{
    ClearSettings, RenderOptions, RenderSize, RenderTarget,
    RenderTargetConfig as VelloTargetConfig, TargetInit, TextureBindings,
};
use wgpu::{CommandEncoder, Device, Queue, TextureFormat, TextureView};
pub use zenui_style::theme::HighContrastColors;
use zenui_style::theme::{MissingToken, Theme, ThemeMode};
use zenui_style::token::ColorToken;
use zenui_style::{Color, ColorRole};

use crate::paint::{PaintCache, PaintStats};
use crate::scene::Scene;

/// GPU 层绘制内建视觉与语义颜色角色时使用的调色板；各字段是 RGBA 字节，
/// 按目标视图的转移函数解释。
///
/// 调色板是 [`Theme`] 的派生视图：[`RenderPalette::from_theme`] 把颜色 token
/// 映射到字段，内建 light/dark/高对比度构造也是同一份映射的便利入口。场景在
/// 构建时从 [`crate::SceneEnv`] 的主题解析出调色板，绘制记录缓存与
/// [`GpuRenderer`] 只使用场景携带的那一份，不再接受独立的调色板输入。
///
/// 纯色（0 或 255）在两种 BGRA 格式下写出相同的字节；中间调在 sRGB 视图上
/// 会再经过一次传输编码。显示用途应请求非 sRGB 视图；只有 sRGB 视图时需要
/// 显式的转换或 blit。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderPalette {
    /// 目标清屏色。
    pub background: [u8; 4],
    /// `view` / `form` 容器底色。
    pub surface: [u8; 4],
    /// 按钮、输入框与复选框底色。
    pub control: [u8; 4],
    /// 指针悬停时的控件底色。
    pub control_hover: [u8; 4],
    /// 指针按下时的控件底色。
    pub control_pressed: [u8; 4],
    /// 默认文本颜色。
    pub text: [u8; 4],
    /// 次要文本颜色。
    pub text_muted: [u8; 4],
    /// 强调色背景上的文本颜色。
    pub text_inverse: [u8; 4],
    /// 禁用文本颜色。
    pub text_disabled: [u8; 4],
    /// 控件边框。
    pub border: [u8; 4],
    /// 选中、按下与 preedit 下划线。
    pub accent: [u8; 4],
    /// 悬停时的强调色。
    pub accent_hover: [u8; 4],
    /// 按下时的强调色。
    pub accent_pressed: [u8; 4],
    /// 危险操作的底色。
    pub danger: [u8; 4],
    /// 悬停时的危险色。
    pub danger_hover: [u8; 4],
    /// selection 高亮。
    pub selection: [u8; 4],
    /// caret。
    pub caret: [u8; 4],
    /// 滚动条轨道。
    pub scrollbar_track: [u8; 4],
    /// 滚动条 thumb。
    pub scrollbar_thumb: [u8; 4],
}

/// 选区高亮的 alpha：强调色半透明覆盖，选中文字仍可读。
const SELECTION_ALPHA: u8 = 80;
/// 浅色主题滚动条轨道的 alpha；深色主题使用略高的 [`DARK_SCROLLBAR_TRACK_ALPHA`]。
const SCROLLBAR_TRACK_ALPHA: u8 = 28;
/// 深色主题滚动条轨道的 alpha。
const DARK_SCROLLBAR_TRACK_ALPHA: u8 = 32;
/// 滚动条 thumb 的 alpha。
const SCROLLBAR_THUMB_ALPHA: u8 = 190;

impl RenderPalette {
    /// 从主题解析绘制调色板。
    ///
    /// 直接映射的颜色 token：
    ///
    /// | 字段 | token |
    /// | --- | --- |
    /// | `background` | `color.background` |
    /// | `surface` | `color.surface` |
    /// | `control` / `control_hover` / `control_pressed` | `color.muted` / `color.muted-hover` / `color.muted-pressed` |
    /// | `text` | `color.foreground` |
    /// | `text_muted` | `color.muted-foreground` |
    /// | `text_inverse` | `color.primary-foreground` |
    /// | `text_disabled` | `color.disabled-foreground` |
    /// | `border` | `color.border` |
    /// | `accent` / `accent_hover` / `accent_pressed` | `color.primary` / `color.primary-hover` / `color.primary-pressed` |
    /// | `danger` / `danger_hover` | `color.destructive` / `color.destructive-hover` |
    ///
    /// 没有独立 token 的字段由基础 token 按文档化的 alpha 派生：
    ///
    /// - `selection` 是 `color.primary` 的 RGB 加 80 alpha；
    /// - `caret` 是 `color.foreground`；
    /// - light 与自定义主题的 `scrollbar_track` 是 `color.foreground` 的 RGB 加
    ///   28 alpha，dark 用 32 alpha；高对比度用不透明的 `color.muted`；
    /// - light、dark 与自定义主题的 `scrollbar_thumb` 是
    ///   `color.muted-foreground` 的 RGB 加 190 alpha；高对比度用不透明的
    ///   `color.border`。
    ///
    /// 内建主题因此逐字段复现迁移前的 light/dark/高对比度调色板。
    ///
    /// # Errors
    ///
    /// 主题缺少任一被映射的颜色 token 时返回 [`MissingToken`]；不回退默认值。
    pub fn from_theme(theme: &Theme) -> Result<Self, MissingToken> {
        let color = |token| theme.color(token);
        Ok(Self {
            background: color(ColorToken::Background)?,
            surface: color(ColorToken::Surface)?,
            control: color(ColorToken::Muted)?,
            control_hover: color(ColorToken::MutedHover)?,
            control_pressed: color(ColorToken::MutedPressed)?,
            text: color(ColorToken::Foreground)?,
            text_muted: color(ColorToken::MutedForeground)?,
            text_inverse: color(ColorToken::PrimaryForeground)?,
            text_disabled: color(ColorToken::DisabledForeground)?,
            border: color(ColorToken::Border)?,
            accent: color(ColorToken::Primary)?,
            accent_hover: color(ColorToken::PrimaryHover)?,
            accent_pressed: color(ColorToken::PrimaryPressed)?,
            danger: color(ColorToken::Destructive)?,
            danger_hover: color(ColorToken::DestructiveHover)?,
            selection: with_alpha(color(ColorToken::Primary)?, SELECTION_ALPHA),
            caret: color(ColorToken::Foreground)?,
            scrollbar_track: match theme.mode() {
                ThemeMode::HighContrast => color(ColorToken::Muted)?,
                ThemeMode::Dark => {
                    with_alpha(color(ColorToken::Foreground)?, DARK_SCROLLBAR_TRACK_ALPHA)
                }
                ThemeMode::Light | ThemeMode::Custom => {
                    with_alpha(color(ColorToken::Foreground)?, SCROLLBAR_TRACK_ALPHA)
                }
            },
            scrollbar_thumb: match theme.mode() {
                ThemeMode::HighContrast => color(ColorToken::Border)?,
                ThemeMode::Light | ThemeMode::Dark | ThemeMode::Custom => {
                    with_alpha(color(ColorToken::MutedForeground)?, SCROLLBAR_THUMB_ALPHA)
                }
            },
        })
    }

    /// 浅色主题的派生调色板；等价于 [`RenderPalette::from_theme`] 加
    /// [`Theme::light`]。
    pub fn light() -> Self {
        Self::from_theme(&Theme::light()).expect("the built-in light theme covers every token")
    }

    /// 深色主题的派生调色板；等价于 [`RenderPalette::from_theme`] 加
    /// [`Theme::dark`]。
    pub fn dark() -> Self {
        Self::from_theme(&Theme::dark()).expect("the built-in dark theme covers every token")
    }

    /// 高对比度主题的派生调色板：语义角色与内建视觉改用系统颜色。
    ///
    /// 高对比度没有独立的破坏性颜色，`danger` 与 `accent` 共用 highlight；
    /// `selection` 保留半透明覆盖。显式字面颜色不受调色板影响。
    pub fn high_contrast(colors: HighContrastColors) -> Self {
        Self::from_theme(&Theme::high_contrast(colors))
            .expect("the built-in high-contrast theme covers every token")
    }
}

const fn with_alpha(color: [u8; 4], alpha: u8) -> [u8; 4] {
    [color[0], color[1], color[2], alpha]
}

impl Default for RenderPalette {
    fn default() -> Self {
        Self::light()
    }
}

/// 渲染目标的物理像素格式与尺寸。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderTargetConfig {
    format: TextureFormat,
    width: u16,
    height: u16,
}

impl RenderTargetConfig {
    /// 只接受 `Bgra8Unorm` 与 `Bgra8UnormSrgb`，并要求非零尺寸。
    pub fn new(format: TextureFormat, width: u16, height: u16) -> Result<Self, RenderError> {
        if !matches!(
            format,
            TextureFormat::Bgra8Unorm | TextureFormat::Bgra8UnormSrgb
        ) {
            return Err(RenderError::UnsupportedFormat { format });
        }
        if width == 0 || height == 0 {
            return Err(RenderError::InvalidTargetSize { width, height });
        }
        Ok(Self {
            format,
            width,
            height,
        })
    }

    /// 目标视图的纹理格式。
    /// 目标视图必须匹配的纹理格式。
    pub const fn format(self) -> TextureFormat {
        self.format
    }

    /// 目标视图必须匹配的物理宽度。
    pub const fn width(self) -> u16 {
        self.width
    }

    /// 目标视图必须匹配的物理高度。
    pub const fn height(self) -> u16 {
        self.height
    }

    fn vello(self) -> VelloTargetConfig {
        VelloTargetConfig {
            format: self.format,
            width: self.width,
            height: self.height,
        }
    }
}

/// 一个 wgpu 设备与队列；适配器或设备不可用时返回明确错误。
pub struct GpuContext {
    device: Device,
    queue: Queue,
}

impl GpuContext {
    /// 请求默认适配器与设备。没有可用适配器时返回 [`RenderError::NoAdapter`]。
    pub fn new() -> Result<Self, RenderError> {
        pollster::block_on(async {
            let adapter = wgpu::Instance::default()
                .request_adapter(&Default::default())
                .await
                .map_err(|_| RenderError::NoAdapter)?;
            let (device, queue) =
                adapter
                    .request_device(&Default::default())
                    .await
                    .map_err(|error| RenderError::NoDevice {
                        message: error.to_string(),
                    })?;
            Ok(Self { device, queue })
        })
    }

    /// 创建设备时使用的 wgpu device。
    pub const fn device(&self) -> &Device {
        &self.device
    }

    /// 与设备配套的 wgpu queue。
    pub const fn queue(&self) -> &Queue {
        &self.queue
    }
}

/// 持有 vello 资源与目标配置的渲染器；每次渲染完整重放 [`Scene`]。
///
/// 绘制颜色来自场景携带的主题派生调色板，渲染器不保存独立调色板。
pub struct GpuRenderer {
    renderer: vello_gpu::Renderer,
    resources: vello_gpu::Resources,
    depth: TextureView,
    config: RenderTargetConfig,
}

impl GpuRenderer {
    /// 为目标配置创建渲染器；视图必须与该配置的格式和尺寸一致。
    pub fn new(context: &GpuContext, config: RenderTargetConfig) -> Self {
        Self::from_parts(context.device(), context.queue(), config)
    }

    /// 用已有的 device/queue 创建渲染器；surface 宿主可复用它的适配器。
    pub fn from_parts(device: &Device, queue: &Queue, config: RenderTargetConfig) -> Self {
        let (renderer, resources) = vello_gpu::Renderer::new(device, queue, &config.vello());
        let depth = renderer.create_depth_texture_view(&RenderSize {
            width: config.width,
            height: config.height,
        });
        Self {
            renderer,
            resources,
            depth,
            config,
        }
    }

    /// 调整目标尺寸；复用已有的 vello 渲染器与资源，只重建深度视图。
    ///
    /// vello 在每帧准备阶段按目标尺寸更新配置缓冲，因此窗口缩放不需要重建
    /// pipeline 与渲染资源。
    pub fn resize(&mut self, config: RenderTargetConfig) {
        self.depth = self.renderer.create_depth_texture_view(&RenderSize {
            width: config.width,
            height: config.height,
        });
        self.config = config;
    }

    /// 把场景编码进 `encoder`；调用方负责提交。
    ///
    /// 使用一次性记录缓存：本次调用重建全部记录并编码完整帧，不保留状态。
    /// 需要跨帧复用记录时使用 [`GpuRenderer::render_prepared`]。
    pub fn render(
        &mut self,
        scene: &Scene,
        target: &TextureView,
        encoder: &mut CommandEncoder,
    ) -> Result<(), RenderError> {
        let mut paint = PaintCache::new();
        self.render_prepared(scene, &mut paint, target, encoder)
            .map(|_| ())
    }

    /// 用窗口保留的绘制记录编码完整帧；返回本帧的绘制计数。
    ///
    /// 调用方通常先 [`PaintCache::prepare`] 检查 damage 并调度重绘，再调用
    /// 这里编码；同一份场景重复准备不会重建记录。呈现仍是完整帧：记录覆盖
    /// 场景的全部可见元素，不依赖上一帧后备缓冲。绘制颜色与清屏色都取自
    /// 场景携带的主题派生调色板。
    pub fn render_prepared(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        target: &TextureView,
        encoder: &mut CommandEncoder,
    ) -> Result<PaintStats, RenderError> {
        let stats = paint.prepare(scene);
        let frame = paint.frame().ok_or_else(|| RenderError::Render {
            message: String::from("the paint cache has no prepared frame"),
        })?;
        let palette = frame.palette;
        let mut vello_scene = vello_gpu::Scene::new(self.config.width, self.config.height);
        crate::paint::encode(
            frame,
            scene.viewport().scale(),
            palette,
            &mut vello_scene,
            &mut self.resources,
        )?;
        let mut options = RenderOptions::default();
        options.target_init = TargetInit::Clear(ClearSettings::Viewport {
            color: crate::paint::color(palette.background),
        });
        self.renderer
            .render(
                &vello_scene,
                &mut self.resources,
                encoder,
                RenderTarget {
                    view: target,
                    depth_view: Some(&self.depth),
                },
                &TextureBindings::new(),
                options,
            )
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })?;
        Ok(stats)
    }
}

/// GPU 渲染失败；没有 panics。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RenderError {
    /// 没有可用的 wgpu 适配器。
    NoAdapter,
    /// 适配器拒绝创建设备。
    NoDevice {
        /// 底层错误描述。
        message: String,
    },
    /// 目标格式不是受支持的 BGRA 格式。
    UnsupportedFormat {
        /// 被拒绝的格式。
        format: TextureFormat,
    },
    /// 目标尺寸为零。
    InvalidTargetSize {
        /// 请求的物理宽度。
        width: u16,
        /// 请求的物理高度。
        height: u16,
    },
    /// vello 或 glifo 渲染失败。
    Render {
        /// 底层错误描述。
        message: String,
    },
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter => f.write_str("no usable wgpu adapter"),
            Self::NoDevice { message } => write!(f, "wgpu device creation failed: {message}"),
            Self::UnsupportedFormat { format } => {
                write!(f, "unsupported render target format {format:?}")
            }
            Self::InvalidTargetSize { width, height } => {
                write!(
                    f,
                    "render target size must be non-zero, got {width}x{height}"
                )
            }
            Self::Render { message } => write!(f, "GPU rendering failed: {message}"),
        }
    }
}

impl Error for RenderError {}

/// 颜色角色或字面量到当前调色板的 RGBA 字节。
pub(crate) fn resolve_color(color: Color, palette: RenderPalette) -> [u8; 4] {
    match color {
        Color::Role(role) => role_color(role, palette),
        Color::Literal(rgba) => rgba,
    }
}

/// 语义角色到当前调色板的分派；暗色调色板只需提供同一组字段。
fn role_color(role: ColorRole, palette: RenderPalette) -> [u8; 4] {
    match role {
        ColorRole::Surface => palette.surface,
        ColorRole::Control => palette.control,
        ColorRole::ControlHover => palette.control_hover,
        ColorRole::ControlPressed => palette.control_pressed,
        ColorRole::Accent => palette.accent,
        ColorRole::AccentHover => palette.accent_hover,
        ColorRole::AccentPressed => palette.accent_pressed,
        ColorRole::Danger => palette.danger,
        ColorRole::DangerHover => palette.danger_hover,
        ColorRole::TextDefault => palette.text,
        ColorRole::TextMuted => palette.text_muted,
        ColorRole::TextInverse => palette.text_inverse,
        ColorRole::TextDisabled => palette.text_disabled,
        ColorRole::BorderDefault => palette.border,
        ColorRole::BorderAccent => palette.accent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLORS: HighContrastColors = HighContrastColors {
        window: [1, 2, 3, 255],
        window_text: [4, 5, 6, 255],
        button_face: [7, 8, 9, 255],
        button_highlight: [10, 11, 12, 255],
        button_shadow: [13, 14, 15, 255],
        gray_text: [16, 17, 18, 255],
        highlight: [19, 20, 21, 255],
        highlight_text: [22, 23, 24, 255],
        window_frame: [25, 26, 27, 255],
    };

    #[test]
    fn high_contrast_maps_every_semantic_role_to_a_system_color() {
        let palette = RenderPalette::high_contrast(COLORS);
        let roles = [
            (ColorRole::Surface, COLORS.window),
            (ColorRole::Control, COLORS.button_face),
            (ColorRole::ControlHover, COLORS.button_highlight),
            (ColorRole::ControlPressed, COLORS.button_shadow),
            (ColorRole::Accent, COLORS.highlight),
            (ColorRole::AccentHover, COLORS.highlight),
            (ColorRole::AccentPressed, COLORS.highlight),
            (ColorRole::Danger, COLORS.highlight),
            (ColorRole::DangerHover, COLORS.highlight),
            (ColorRole::TextDefault, COLORS.window_text),
            (ColorRole::TextMuted, COLORS.gray_text),
            (ColorRole::TextInverse, COLORS.highlight_text),
            (ColorRole::TextDisabled, COLORS.gray_text),
            (ColorRole::BorderDefault, COLORS.window_frame),
            (ColorRole::BorderAccent, COLORS.highlight),
        ];
        for (role, expected) in roles {
            assert_eq!(role_color(role, palette), expected, "role {role:?}");
        }
        assert_eq!(palette.background, COLORS.window);
        assert_eq!(palette.caret, COLORS.window_text);
        assert_eq!(palette.selection, [19, 20, 21, 80]);
        assert_eq!(palette.scrollbar_track, COLORS.button_face);
        assert_eq!(palette.scrollbar_thumb, COLORS.window_frame);
    }

    #[test]
    fn explicit_literal_colors_are_not_remapped_by_high_contrast() {
        let literal = [40, 41, 42, 43];
        assert_eq!(
            resolve_color(
                Color::Literal(literal),
                RenderPalette::high_contrast(COLORS)
            ),
            literal
        );
    }

    #[test]
    fn the_light_theme_reproduces_the_previous_light_palette() {
        assert_eq!(
            RenderPalette::from_theme(&Theme::light()).expect("the light theme is complete"),
            RenderPalette::light()
        );
        let palette = RenderPalette::light();
        assert_eq!(palette.background, [244, 244, 245, 255]);
        assert_eq!(palette.surface, [255, 255, 255, 255]);
        assert_eq!(palette.control, [228, 228, 231, 255]);
        assert_eq!(palette.text, [24, 24, 27, 255]);
        assert_eq!(palette.accent, [37, 99, 235, 255]);
        assert_eq!(palette.selection, [37, 99, 235, 80]);
        assert_eq!(palette.caret, [24, 24, 27, 255]);
        assert_eq!(palette.scrollbar_track, [24, 24, 27, 28]);
        assert_eq!(palette.scrollbar_thumb, [82, 82, 91, 190]);
    }

    #[test]
    fn the_dark_theme_reproduces_the_previous_dark_palette() {
        assert_eq!(
            RenderPalette::from_theme(&Theme::dark()).expect("the dark theme is complete"),
            RenderPalette::dark()
        );
        let palette = RenderPalette::dark();
        assert_eq!(palette.background, [9, 9, 11, 255]);
        assert_eq!(palette.surface, [24, 24, 27, 255]);
        assert_eq!(palette.text, [250, 250, 250, 255]);
        assert_eq!(palette.accent, [96, 165, 250, 255]);
        assert_eq!(palette.selection, [96, 165, 250, 80]);
        assert_eq!(palette.scrollbar_track, [250, 250, 250, 32]);
        assert_eq!(palette.scrollbar_thumb, [161, 161, 170, 190]);
    }

    #[test]
    fn a_custom_theme_derives_the_documented_alphas() {
        use zenui_style::token::{TokenId, TokenValue};

        let mut theme = Theme::empty();
        let mut set = |token: ColorToken, rgba: [u8; 4]| {
            theme
                .set(TokenId::Color(token), TokenValue::Color(rgba))
                .expect("a color value fits a color token");
        };
        set(ColorToken::Background, [1, 1, 1, 255]);
        set(ColorToken::Surface, [2, 2, 2, 255]);
        set(ColorToken::Foreground, [4, 5, 6, 255]);
        set(ColorToken::Muted, [7, 8, 9, 255]);
        set(ColorToken::MutedHover, [8, 9, 10, 255]);
        set(ColorToken::MutedPressed, [9, 10, 11, 255]);
        set(ColorToken::MutedForeground, [10, 11, 12, 255]);
        set(ColorToken::DisabledForeground, [11, 12, 13, 255]);
        set(ColorToken::Border, [12, 13, 14, 255]);
        set(ColorToken::Primary, [13, 14, 15, 255]);
        set(ColorToken::PrimaryHover, [14, 15, 16, 255]);
        set(ColorToken::PrimaryPressed, [15, 16, 17, 255]);
        set(ColorToken::PrimaryForeground, [16, 17, 18, 255]);
        set(ColorToken::Destructive, [17, 18, 19, 255]);
        set(ColorToken::DestructiveHover, [18, 19, 20, 255]);

        let palette = RenderPalette::from_theme(&theme).expect("every mapped token is set");
        assert_eq!(theme.mode(), ThemeMode::Custom);
        assert_eq!(palette.background, [1, 1, 1, 255]);
        assert_eq!(palette.surface, [2, 2, 2, 255]);
        assert_eq!(palette.control, [7, 8, 9, 255]);
        assert_eq!(palette.text, [4, 5, 6, 255]);
        assert_eq!(palette.selection, [13, 14, 15, 80]);
        assert_eq!(palette.caret, [4, 5, 6, 255]);
        assert_eq!(palette.scrollbar_track, [4, 5, 6, 28]);
        assert_eq!(palette.scrollbar_thumb, [10, 11, 12, 190]);
    }

    #[test]
    fn a_missing_palette_token_is_an_explicit_error() {
        let error = RenderPalette::from_theme(&Theme::empty()).expect_err("the empty theme");
        assert_eq!(
            error.token(),
            zenui_style::token::TokenId::Color(ColorToken::Background)
        );
    }
}
