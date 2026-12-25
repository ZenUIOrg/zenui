//! GPU 渲染层：把 [`Scene`] 通过 `vello_gpu`/wgpu 画进任意 [`TextureView`]。
//!
//! 场景几何是逻辑像素；渲染时按 `Scene::viewport().scale()` 变换成物理像素。
//! 目标视图的格式与尺寸由 [`RenderTargetConfig`] 声明，视图必须匹配。绘制
//! 颜色来自场景携带的主题派生调色板（[`Scene::palette`]），渲染器不保存
//! 第二份调色板。

mod backdrop_graph;
mod backdrop_plan;
pub(crate) mod filter_graph;
mod filter_pipeline;
mod filter_schedule;
mod mask_pipeline;
mod persistent;
mod sdf_backdrop;
mod sdf_pipeline;
mod sdf_planner;

pub use persistent::PersistentTarget;
pub(crate) use sdf_planner::HybridVelloAction;

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use vello_gpu::{
    ClearSettings, MemorySettings, RenderOptions, RenderSettings, RenderSize, RenderTarget,
    RenderTargetConfig as VelloTargetConfig, SizeU16, TargetInit, TextureBindings, TextureId,
};
use wgpu::{CommandEncoder, Device, Queue, TextureFormat, TextureView};
use zenui_style::Color;
pub use zenui_style::theme::HighContrastColors;
use zenui_style::theme::{MissingToken, Theme, ThemeMode};
use zenui_style::token::ColorToken;

use crate::image::{ImageAsset, ImageHandle};
use crate::paint::PaintFrame;
use crate::paint::{PaintCache, PaintStats};
use crate::scene::Scene;

/// GPU 层绘制内建视觉时使用的调色板；各字段是 RGBA 字节，按目标视图的转移
/// 函数解释。
///
/// 调色板只是 [`Theme`] 的派生视图：[`RenderPalette::from_theme`] 是唯一的
/// 构造入口，把颜色 token 映射到字段。场景在构建时从 [`crate::SceneEnv`] 的
/// 主题派生调色板，绘制记录缓存与 [`GpuRenderer`] 只使用场景携带的那一份；
/// 没有与主题并列的内建 palette，也没有静默回退。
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
    /// 焦点环的默认颜色；`outline` 未声明颜色时使用。
    pub ring: [u8; 4],
    /// 焦点环外沿的颜色。
    pub ring_border: [u8; 4],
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
    /// | `ring` / `ring_border` | `color.ring` / `color.ring-border` |
    ///
    /// 没有独立 token 的字段由基础 token 按文档化的 alpha 派生：
    ///
    /// - `selection` 是 `color.primary` 的 RGB 加 80 alpha；内建主题下
    ///   `color.selection` 与 `color.primary` 取值相同；
    /// - `caret` 是 `color.foreground`；
    /// - light 与自定义主题的 `scrollbar_track` 是 `color.foreground` 的 RGB 加
    ///   28 alpha，dark 用 32 alpha；高对比度用不透明的 `color.muted`；
    /// - light、dark 与自定义主题的 `scrollbar_thumb` 是
    ///   `color.muted-foreground` 的 RGB 加 190 alpha；高对比度用不透明的
    ///   `color.border`。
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
            ring: color(ColorToken::Ring)?,
            ring_border: color(ColorToken::RingBorder)?,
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
}

const fn with_alpha(color: [u8; 4], alpha: u8) -> [u8; 4] {
    [color[0], color[1], color[2], alpha]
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
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    ..Default::default()
                })
                .await
                .map_err(|_| RenderError::NoAdapter)?;
            let required_limits = wgpu::Limits {
                max_non_sampler_bindings: adapter.limits().max_non_sampler_bindings.min(4_096),
                ..Default::default()
            };
            let desc = wgpu::DeviceDescriptor {
                label: Some("zenui render device"),
                required_features: wgpu::Features::empty(),
                required_limits,
                memory_hints: wgpu::MemoryHints::Manual {
                    suballocated_device_memory_block_size: (4 * 1024 * 1024)..(8 * 1024 * 1024),
                },
                ..Default::default()
            };
            let (device, queue) =
                adapter
                    .request_device(&desc)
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

/// 图像纹理常驻缓存上限；超出时按最近最少使用驱逐非本帧纹理，避免长生命周期图片流泄漏显存。
const MAX_RESIDENT_IMAGE_TEXTURES: usize = 512;

/// 一份图像内容上传到当前设备后的纹理。
///
/// 纹理与 `epoch` 绑定：渲染器实例拥有唯一的设备代际，条目只在同一代际内
/// 复用；设备丢失后宿主重建渲染器与 device，旧纹理随之失效。
struct CachedImageTexture {
    epoch: u64,
    last_used_frame: u64,
    view: TextureView,
}

/// 渲染器的图像纹理缓存计数；用于诊断与离屏回归。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImageTextureStats {
    epoch: u64,
    uploads: u64,
    resident: usize,
}

impl ImageTextureStats {
    /// 当前渲染器的设备代际。
    pub const fn epoch(self) -> u64 {
        self.epoch
    }

    /// 本渲染器累计上传的图像纹理数；设备代际内每份内容只上传一次。
    pub const fn uploads(self) -> u64 {
        self.uploads
    }

    /// 当前仍驻留的纹理数。
    pub const fn resident(self) -> usize {
        self.resident
    }
}

/// 进程内的设备代际计数器；每个 [`GpuRenderer`] 实例拿到唯一代际。
static NEXT_DEVICE_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 持有 vello 资源与目标配置的渲染器；每次渲染完整重放 [`Scene`]。
///
/// 绘制颜色来自场景携带的主题派生调色板，渲染器不保存独立调色板。图像纹理
/// 按内容身份缓存，并在本实例的设备代际内复用；设备丢失后宿主用新
/// device/queue 构造新渲染器，纹理自然重建。
pub struct GpuRenderer {
    renderer: vello_gpu::Renderer,
    resources: vello_gpu::Resources,
    /// 跨帧复用的主场景编码缓冲，通过 `reset`/`reset_and_resize` 避免每帧重新分配 `StripStorage`。
    main_scene: vello_gpu::Scene,
    /// 非持久直接目标使用的精确尺寸深度视图（按需懒分配，避免窗口拖拽缩放时为持久路径白建深度纹理）。
    depth: Option<(u16, u16, TextureView)>,
    config: RenderTargetConfig,
    device: Device,
    queue: Queue,
    /// 本实例的设备代际；纹理缓存条目必须与它相同才可复用。
    epoch: u64,
    images: HashMap<u64, CachedImageTexture>,
    seen_images: HashSet<u64>,
    image_frame_seq: u64,
    image_uploads: u64,
    /// 按需初始化的统一 WGSL 效果/滤镜后处理管线与离屏纹理池（无滤镜帧保持 `None`）。
    filter_pipelines: Option<filter_pipeline::FilterPipelines>,
    /// 原生 GPU 实例化 SDF 管线（圆角矩形、边框、线性渐变与解析外阴影）及复用批次/规划缓冲。
    sdf_pipelines: Option<sdf_pipeline::SdfPipelines>,
    sdf_batches: sdf_pipeline::SdfBatchBuffers,
    sdf_scratch: sdf_planner::SdfPlannerScratch,
    /// 最近一帧通过原生 SDF 管线绘制的实例统计 `(quads, shadows)`（用于诊断与测试验证）。
    last_sdf_stats: (u32, u32),
}

/// 构造面向桌面 UI 的低显存 `vello_gpu` 内存预算：
/// - 将默认 `4096×4096`（64 MiB）字形图集缩减为 `1024×1024`（4 MiB，最多 4 页按需自动扩容），
///   同步缩小 CPU 侧字形录制场景；
/// - 将中间图层纹理起步下限降至 `256px`（按需扩至设备上限），避免小不透明层默认占满 `512²` 同时保持 4K/5K 宽层兼容。
fn vello_memory_settings(device: &Device) -> MemorySettings {
    let max_layer_dim = u16::try_from(device.limits().max_texture_dimension_2d).unwrap_or(u16::MAX);
    let mut memory = MemorySettings::default();
    memory.layers_config.min_texture_size = SizeU16::new(256);
    memory.layers_config.max_texture_size = SizeU16::new(max_layer_dim);
    memory.glyph_atlas_config.atlas_size = (1024, 1024);
    memory.glyph_atlas_config.max_atlases = 4;
    memory
}

impl GpuRenderer {
    /// 为目标配置创建渲染器；视图必须与该配置的格式和尺寸一致。
    pub fn new(context: &GpuContext, config: RenderTargetConfig) -> Self {
        Self::from_parts(context.device(), context.queue(), config)
    }

    /// 用已有的 device/queue 创建渲染器；surface 宿主可复用它的适配器。
    pub fn from_parts(device: &Device, queue: &Queue, config: RenderTargetConfig) -> Self {
        let settings =
            RenderSettings::default().with_memory_settings(vello_memory_settings(device));
        let (renderer, resources) =
            vello_gpu::Renderer::new_with(device, queue, &config.vello(), settings);
        let main_scene = vello_gpu::Scene::new(config.width.max(1), config.height.max(1));
        Self {
            renderer,
            resources,
            main_scene,
            depth: None,
            config,
            device: device.clone(),
            queue: queue.clone(),
            epoch: NEXT_DEVICE_EPOCH.fetch_add(1, Ordering::Relaxed),
            images: HashMap::new(),
            seen_images: HashSet::new(),
            image_frame_seq: 0,
            image_uploads: 0,
            filter_pipelines: None,
            sdf_pipelines: None,
            sdf_batches: sdf_pipeline::SdfBatchBuffers::default(),
            sdf_scratch: sdf_planner::SdfPlannerScratch::default(),
            last_sdf_stats: (0, 0),
        }
    }

    /// 确保非持久直接目标的深度视图与目标纹理尺寸严格一致。
    fn ensure_depth_view(&mut self, width: u16, height: u16) -> TextureView {
        let matches = self
            .depth
            .as_ref()
            .is_some_and(|(w, h, _)| *w == width && *h == height);
        if !matches {
            let view = self
                .renderer
                .create_depth_texture_view(&RenderSize { width, height });
            self.depth = Some((width, height, view));
        }
        self.depth
            .as_ref()
            .expect("depth view initialized")
            .2
            .clone()
    }

    /// 调整目标尺寸或格式；格式不变时复用已有的 vello 渲染器、资源与滤镜离屏纹理池，
    /// 仅在格式变更时重建管线与资源。
    pub fn resize(&mut self, config: RenderTargetConfig) {
        if self.config.format != config.format {
            let settings =
                RenderSettings::default().with_memory_settings(vello_memory_settings(&self.device));
            let (renderer, resources) =
                vello_gpu::Renderer::new_with(&self.device, &self.queue, &config.vello(), settings);
            self.renderer = renderer;
            self.resources = resources;
            self.depth = None;
        }
        if let Some(pipes) = self.filter_pipelines.as_mut()
            && pipes.format() != config.format
        {
            self.filter_pipelines = None;
        }
        if let Some(sdf) = self.sdf_pipelines.as_mut()
            && sdf.format() != config.format
        {
            self.sdf_pipelines = None;
        }
        self.last_sdf_stats = (0, 0);
        self.config = config;
    }

    /// 返回最近一帧原生 GPU SDF 管线发出的 `(quads, shadows)` 实例数（诊断与回归验证用）。
    pub const fn last_sdf_instance_counts(&self) -> (u32, u32) {
        self.last_sdf_stats
    }

    /// 执行统一三阶段混合绘制（`Pre-SDF -> Single Vello -> Post-SDF`），供全帧与局部编码共用。
    ///
    /// - 混合 SDF 帧（`has_sdf == true`）下不透明背景/边框已由 SDF 管线绘制，Vello 仅绘制前景文字/图标，
    ///   传入 `depth_view: None` 可彻底跳过整桶深度缓冲的分配、清空与回写开销；
    /// - 仅在回退纯 Vello 全帧时按需懒获取与目标同尺寸的深度视图。
    #[allow(clippy::too_many_arguments)]
    fn execute_hybrid_target(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        bindings: &TextureBindings,
        target_view: &TextureView,
        allow_fallback_depth: bool,
        encoder: &mut CommandEncoder,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<u64, RenderError> {
        let empty_backdrops = HashMap::new();
        let hybrid = sdf_planner::plan_hybrid_frame(
            frame,
            scale,
            palette,
            (self.config.width, self.config.height),
            resolved_filters,
            partial,
            &mut self.sdf_scratch,
            &mut self.sdf_batches,
        );

        let has_sdf =
            hybrid.is_some() && (self.sdf_batches.has_pre() || self.sdf_batches.has_post());
        let Some(plan) = hybrid.filter(|_| has_sdf) else {
            self.last_sdf_stats = (0, 0);
            let fallback_depth = if allow_fallback_depth && partial.is_none() {
                let target_tex = target_view.texture();
                let depth_w = u16::try_from(target_tex.width()).unwrap_or(self.config.width);
                let depth_h = u16::try_from(target_tex.height()).unwrap_or(self.config.height);
                Some(self.ensure_depth_view(depth_w, depth_h))
            } else {
                None
            };
            reset_vello_scene(&mut self.main_scene, self.config.width, self.config.height);
            let encoded = match partial {
                Some(p) => crate::paint::encode_partial(
                    frame,
                    p,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    None,
                    tile_budget,
                    &mut self.main_scene,
                    &mut self.resources,
                )?,
                None => crate::paint::encode(
                    frame,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    None,
                    tile_budget,
                    &mut self.main_scene,
                    &mut self.resources,
                )?,
            };
            *glyph_fallbacks += encoded.glyph_fallbacks;
            let mut options = RenderOptions::default();
            // 局部编码目标始终为独立 `scratch_texture` 且仅按 `plan.clear_rects` 回写持久纹理，
            // 统一使用硬件 `LoadOp::Clear`（`ClearSettings::Viewport`），免去 `ClearSettings::Rects`
            // 每帧调用 `create_buffer_init` 分配顶点缓冲与额外清屏 pass 的开销。
            options.target_init = TargetInit::Clear(ClearSettings::Viewport {
                color: crate::paint::color(palette.background),
            });
            self.renderer
                .render(
                    &self.main_scene,
                    &mut self.resources,
                    encoder,
                    RenderTarget {
                        view: target_view,
                        depth_view: fallback_depth.as_ref(),
                    },
                    bindings,
                    options,
                )
                .map_err(|error| RenderError::Render {
                    message: error.to_string(),
                })?;
            return Ok(encoded.ops_encoded);
        };

        self.last_sdf_stats = (
            self.sdf_batches.total_quads(),
            self.sdf_batches.total_shadows(),
        );
        let dst_tex = target_view.texture();
        let target_tex_size = (dst_tex.width(), dst_tex.height());
        let sdf = self.sdf_pipelines.get_or_insert_with(|| {
            sdf_pipeline::SdfPipelines::new(&self.device, self.config.format)
        });
        sdf.upload_frame(
            &self.device,
            &self.queue,
            target_tex_size,
            &self.sdf_batches,
        );

        let bg_clear = sdf_pipeline::premul_clear_color(palette.background);
        let has_pre = self.sdf_batches.has_pre();
        let has_post = self.sdf_batches.has_post();

        // Phase 1: Pre-SDF（若存在则随本 Pass 直接清屏，零额外 Clear Pass）。
        if has_pre {
            sdf.encode_runs(
                encoder,
                target_view,
                Some(bg_clear),
                &self.sdf_batches.pre_runs,
            );
        }

        // Phase 2: 唯一一次 Vello 编码与渲染（若整帧纯 SDF 且无前景/滤镜，则完全跳过 Vello！）。
        let ops_encoded = if plan.any_vello_work {
            reset_vello_scene(&mut self.main_scene, self.config.width, self.config.height);
            let encoded = match partial {
                Some(p) => crate::paint::encode_partial(
                    frame,
                    p,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    Some(&self.sdf_scratch.vello_actions),
                    tile_budget,
                    &mut self.main_scene,
                    &mut self.resources,
                )?,
                None => crate::paint::encode(
                    frame,
                    scale,
                    palette,
                    max_filter_dims,
                    resolved_filters,
                    &empty_backdrops,
                    Some(&self.sdf_scratch.vello_actions),
                    tile_budget,
                    &mut self.main_scene,
                    &mut self.resources,
                )?,
            };
            *glyph_fallbacks += encoded.glyph_fallbacks;
            let mut options = RenderOptions::default();
            options.target_init = if has_pre {
                TargetInit::SrcOver
            } else {
                TargetInit::Clear(ClearSettings::Viewport {
                    color: crate::paint::color(palette.background),
                })
            };
            self.renderer
                .render(
                    &self.main_scene,
                    &mut self.resources,
                    encoder,
                    RenderTarget {
                        view: target_view,
                        depth_view: None,
                    },
                    bindings,
                    options,
                )
                .map_err(|error| RenderError::Render {
                    message: error.to_string(),
                })?;
            encoded.ops_encoded
        } else {
            // 纯 SDF 帧跳过 `vello_gpu::Scene` 编码与提交，使用单源 `plan.pure_sdf_ops_count` 保持 `ops_encoded` 对齐。
            plan.pure_sdf_ops_count
        };

        // Phase 3: Post-SDF（叠加在 Vello 之上的顶层圆角卡片/滚动条等；若既无 Pre 也无 Vello 则附带清屏）。
        if has_post {
            let post_clear = (!has_pre && !plan.any_vello_work).then_some(bg_clear);
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            sdf.encode_runs(
                encoder,
                target_view,
                post_clear,
                &self.sdf_batches.post_runs,
            );
        }

        Ok(ops_encoded)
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
    ///
    /// 当本帧包含非恒等 CSS `filter` 效果组时，内部会先按嵌套深度向本渲染器的
    /// `Queue` 提交离屏滤镜图集子编码器，再将最终主场景编码进调用方 `encoder`。
    pub fn render_prepared(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        target: &TextureView,
        encoder: &mut CommandEncoder,
    ) -> Result<PaintStats, RenderError> {
        let mut stats = paint.prepare(scene);
        let frame = paint.frame().ok_or_else(|| RenderError::Render {
            message: String::from("the paint cache has no prepared frame"),
        })?;
        let palette = frame.palette;
        // 绑定只包含本帧实际绘制的图像；占位与不可见元素不上传纹理。
        let mut bindings = self.sync_image_textures(frame)?;
        let device_max = self
            .device
            .limits()
            .max_texture_dimension_2d
            .min(u32::from(u16::MAX));
        // 窗口尺寸之外预留 512px 滤镜外扩余量（仍受设备 `max_texture_dimension_2d` 约束），
        // 使 4K/5K 满宽元素的小/中模糊阴影无需退化，同时限制超大 blur 膨胀中间纹理。
        let max_filter_w = 4096_u32
            .max(
                u32::from(self.config.width)
                    .next_multiple_of(4)
                    .saturating_add(512),
            )
            .min(device_max);
        let max_filter_h = 4096_u32
            .max(
                u32::from(self.config.height)
                    .next_multiple_of(4)
                    .saturating_add(512),
            )
            .min(device_max);

        let mut glyph_fallbacks = 0_u64;
        let mut tile_budget = crate::paint::MAX_FRAME_BG_TILES;
        if filter_graph::frame_has_active_backdrops(frame) {
            self.last_sdf_stats = (0, 0);
            let target_tex = target.texture();
            let depth_w = u16::try_from(target_tex.width()).unwrap_or(self.config.width);
            let depth_h = u16::try_from(target_tex.height()).unwrap_or(self.config.height);
            let depth_view = self.ensure_depth_view(depth_w, depth_h);
            let encoded = backdrop_graph::render_frame_with_backdrops(
                &self.device,
                &self.queue,
                self.config.format,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scene.viewport().scale(),
                frame,
                target,
                Some(&depth_view),
                encoder,
                &mut self.renderer,
                &mut self.resources,
                &mut self.filter_pipelines,
                &mut bindings,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(encoded.glyph_fallbacks);
            stats.set_ops_encoded(encoded.ops_encoded, false);
            return Ok(stats);
        }

        let resolved_filters = if filter_graph::frame_has_active_filters(frame) {
            filter_graph::execute_filter_graph(
                &self.device,
                &self.queue,
                self.config.format,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scene.viewport().scale(),
                frame,
                None,
                &mut self.renderer,
                &mut self.resources,
                &mut self.filter_pipelines,
                &mut bindings,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?
        } else {
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            HashMap::new()
        };

        let ops_encoded = self.execute_hybrid_target(
            frame,
            scene.viewport().scale(),
            palette,
            (max_filter_w, max_filter_h),
            &resolved_filters,
            None,
            &bindings,
            target,
            true,
            encoder,
            &mut glyph_fallbacks,
            &mut tile_budget,
        )?;
        stats.set_glyph_fallbacks(glyph_fallbacks);
        stats.set_ops_encoded(ops_encoded, false);
        Ok(stats)
    }

    /// 用事务性持久目标 [`PersistentTarget`] 编码本帧：前置条件全部满足时走 damage-closed 局部编码
    /// （在暂存纹理上以硬件 `LoadOp::Clear` 与 `depth_view: None` 光栅化受影响条目，
    /// 再按物理像素对齐的 `clear_rects` 经硬件 `copy_texture_to_texture` 精确回写持久纹理），否则无缝回退整帧渲染。
    ///
    /// 调用方须在 `queue.submit` 成功后调用 [`PersistentTarget::commit_submitted`]，
    /// 并在 `present` 失败 / 设备丢失 / 尺寸或缩放变化时调用 [`PersistentTarget::invalidate`]。
    pub fn render_prepared_persistent(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        persistent: &mut PersistentTarget,
        encoder: &mut CommandEncoder,
    ) -> Result<PaintStats, RenderError> {
        let mut stats = paint.prepare(scene);
        let frame = paint.frame().ok_or_else(|| RenderError::Render {
            message: String::from("the paint cache has no prepared frame"),
        })?;
        let palette = frame.palette;
        let scale = scene.viewport().scale();
        persistent.ensure_compatible_for_epoch(
            &self.device,
            self.epoch,
            self.config.width,
            self.config.height,
            self.config.format,
            scale,
            palette,
        );
        let effective_damage = persistent.effective_damage(stats.damage(), scene.viewport());
        // 在任何 GPU 编码或提交前先登记未提交脏区，确保中途出错或跳过提交时绝不丢脏。
        persistent.note_uncommitted(stats.damage(), scene.viewport());

        let can_try_partial = persistent.is_valid() && !stats.full_rebuild();
        if can_try_partial && effective_damage.is_empty() {
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            self.last_sdf_stats = (0, 0);
            stats.set_ops_encoded(0, true);
            return Ok(stats);
        }

        let partial_plan = if can_try_partial {
            crate::paint::plan_partial_encode(
                frame,
                &effective_damage,
                scale,
                self.config.width,
                self.config.height,
            )
        } else {
            None
        };

        let mut bindings = self.sync_image_textures(frame)?;
        let device_max = self
            .device
            .limits()
            .max_texture_dimension_2d
            .min(u32::from(u16::MAX));
        let max_filter_w = 4096_u32
            .max(
                u32::from(self.config.width)
                    .next_multiple_of(4)
                    .saturating_add(512),
            )
            .min(device_max);
        let max_filter_h = 4096_u32
            .max(
                u32::from(self.config.height)
                    .next_multiple_of(4)
                    .saturating_add(512),
            )
            .min(device_max);

        let mut glyph_fallbacks = 0_u64;
        let mut tile_budget = crate::paint::MAX_FRAME_BG_TILES;

        if let Some(plan) = partial_plan {
            let resolved_filters = if !plan.active_filter_spans.is_empty() {
                filter_graph::execute_filter_graph(
                    &self.device,
                    &self.queue,
                    self.config.format,
                    (self.config.width, self.config.height),
                    (max_filter_w, max_filter_h),
                    scale,
                    frame,
                    Some(&plan.active_filter_spans),
                    &mut self.renderer,
                    &mut self.resources,
                    &mut self.filter_pipelines,
                    &mut bindings,
                    &mut glyph_fallbacks,
                    &mut tile_budget,
                )?
            } else {
                if let Some(pipes) = self.filter_pipelines.as_mut() {
                    pipes.note_idle_frame();
                }
                HashMap::new()
            };

            let (_, scratch_view) = persistent.ensure_scratch(&self.device);
            let ops_encoded = self.execute_hybrid_target(
                frame,
                scale,
                palette,
                (max_filter_w, max_filter_h),
                &resolved_filters,
                Some(&plan),
                &bindings,
                scratch_view,
                false,
                encoder,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(glyph_fallbacks);
            stats.set_ops_encoded(ops_encoded, true);

            if let Some((scratch_tex, target_tex)) = persistent.scratch_and_target() {
                for rect in &plan.clear_rects {
                    let w = u32::from(rect.x1.saturating_sub(rect.x0));
                    let h = u32::from(rect.y1.saturating_sub(rect.y0));
                    if w == 0 || h == 0 {
                        continue;
                    }
                    let origin = wgpu::Origin3d {
                        x: u32::from(rect.x0),
                        y: u32::from(rect.y0),
                        z: 0,
                    };
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: scratch_tex,
                            mip_level: 0,
                            origin,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: target_tex,
                            mip_level: 0,
                            origin,
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d {
                            width: w,
                            height: h,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            return Ok(stats);
        }

        // 任一局部编码前置条件未满足：全帧重建写入持久目标。
        if filter_graph::frame_has_active_backdrops(frame) {
            self.last_sdf_stats = (0, 0);
            let persistent_depth = persistent.ensure_depth_view(&self.device).clone();
            let target_view = persistent
                .view()
                .expect("ensure_compatible initialized view");
            let encoded = backdrop_graph::render_frame_with_backdrops(
                &self.device,
                &self.queue,
                self.config.format,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scale,
                frame,
                target_view,
                Some(&persistent_depth),
                encoder,
                &mut self.renderer,
                &mut self.resources,
                &mut self.filter_pipelines,
                &mut bindings,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(encoded.glyph_fallbacks);
            stats.set_ops_encoded(encoded.ops_encoded, false);
            return Ok(stats);
        }

        let target_view = persistent
            .view()
            .expect("ensure_compatible initialized view");

        let resolved_filters = if filter_graph::frame_has_active_filters(frame) {
            filter_graph::execute_filter_graph(
                &self.device,
                &self.queue,
                self.config.format,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scale,
                frame,
                None,
                &mut self.renderer,
                &mut self.resources,
                &mut self.filter_pipelines,
                &mut bindings,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?
        } else {
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            HashMap::new()
        };

        let ops_encoded = self.execute_hybrid_target(
            frame,
            scale,
            palette,
            (max_filter_w, max_filter_h),
            &resolved_filters,
            None,
            &bindings,
            target_view,
            true,
            encoder,
            &mut glyph_fallbacks,
            &mut tile_budget,
        )?;
        stats.set_glyph_fallbacks(glyph_fallbacks);
        stats.set_ops_encoded(ops_encoded, false);
        Ok(stats)
    }
}

impl GpuRenderer {
    /// 当前渲染器的设备代际；重建渲染器会得到新代际。
    pub const fn device_epoch(&self) -> u64 {
        self.epoch
    }

    /// 本渲染器的图像纹理缓存计数。
    pub fn image_texture_stats(&self) -> ImageTextureStats {
        ImageTextureStats {
            epoch: self.epoch,
            uploads: self.image_uploads,
            resident: self.images.len(),
        }
    }

    /// 为这一帧绘制到的图像准备纹理，并返回 vello 的运行时绑定。
    ///
    /// 内容身份相同的多个元素共享一次上传；跨帧复用同一代际的纹理。条目
    /// 代际与渲染器不一致时丢弃并重新上传——这是设备重建后的正常路径。
    fn sync_image_textures(&mut self, frame: &PaintFrame) -> Result<TextureBindings, RenderError> {
        let mut bindings = TextureBindings::new();
        if frame.display_list.image_item_indices.is_empty() {
            if self.images.len() > MAX_RESIDENT_IMAGE_TEXTURES {
                self.image_frame_seq = self.image_frame_seq.saturating_add(1);
                let cur_seq = self.image_frame_seq;
                self.evict_stale_images(cur_seq);
            }
            return Ok(bindings);
        }
        self.image_frame_seq = self.image_frame_seq.saturating_add(1);
        let cur_seq = self.image_frame_seq;
        self.seen_images.clear();
        for &item_idx in frame.display_list.image_item_indices.iter() {
            let item = &frame.display_list.items[item_idx as usize];
            let crate::scene::DisplayPayload::Element { element, .. } = &item.payload else {
                continue;
            };
            let Some(image) = &element.image else {
                continue;
            };
            if image.is_placeholder() {
                continue;
            }
            let Some(asset) = image.asset() else {
                continue;
            };
            let handle = asset.handle();
            if !self.seen_images.insert(handle.id()) {
                continue;
            }
            let view = self.image_view(handle, asset, cur_seq)?;
            bindings.insert(TextureId(handle.id()), view);
        }
        self.evict_stale_images(cur_seq);
        Ok(bindings)
    }

    /// 驱逐超过常驻上限且本帧未被引用的最旧图像纹理，绝不驱逐本帧活跃纹理。
    fn evict_stale_images(&mut self, cur_seq: u64) {
        if self.images.len() <= MAX_RESIDENT_IMAGE_TEXTURES {
            return;
        }
        let excess = self.images.len() - MAX_RESIDENT_IMAGE_TEXTURES;
        let mut candidates: Vec<(u64, u64)> = self
            .images
            .iter()
            .filter(|(_, entry)| entry.last_used_frame < cur_seq)
            .map(|(&id, entry)| (entry.last_used_frame, id))
            .collect();
        if candidates.is_empty() {
            return;
        }
        candidates.sort_unstable();
        for &(_, id) in candidates.iter().take(excess) {
            self.images.remove(&id);
        }
    }

    /// 取当前代际内的图像纹理；缺失或代际过期时上传。
    fn image_view(
        &mut self,
        handle: ImageHandle,
        asset: &ImageAsset,
        cur_seq: u64,
    ) -> Result<TextureView, RenderError> {
        if let Some(cached) = self.images.get_mut(&handle.id())
            && cached.epoch == self.epoch
        {
            cached.last_used_frame = cur_seq;
            return Ok(cached.view.clone());
        }
        // 代际过期或从未上传：旧条目属于已废弃的设备对象，先移除再重建。
        self.images.remove(&handle.id());
        self.upload_image(handle, asset, cur_seq)
    }

    fn upload_image(
        &mut self,
        handle: ImageHandle,
        asset: &ImageAsset,
        cur_seq: u64,
    ) -> Result<TextureView, RenderError> {
        let limit = self.device.limits().max_texture_dimension_2d;
        if handle.width() > limit || handle.height() > limit {
            return Err(RenderError::ImageTooLarge {
                width: handle.width(),
                height: handle.height(),
                limit,
            });
        }
        let size = wgpu::Extent3d {
            width: handle.width(),
            height: handle.height(),
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("zenui image texture"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // 规范化像素是行紧凑的 RGBA8；`write_texture` 不要求 256 字节行对齐。
        self.queue.write_texture(
            texture.as_image_copy(),
            asset.pixels(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(handle.width() * 4),
                rows_per_image: Some(handle.height()),
            },
            size,
        );
        let view = texture.create_view(&Default::default());
        self.images.insert(
            handle.id(),
            CachedImageTexture {
                epoch: self.epoch,
                last_used_frame: cur_seq,
                view: view.clone(),
            },
        );
        self.image_uploads += 1;
        Ok(view)
    }
}

/// 复用既有 `vello_gpu::Scene` 缓冲，仅在目标尺寸变化时调整分辨率，避免每帧重新分配内部条带存储。
#[inline]
pub(super) fn reset_vello_scene(scene: &mut vello_gpu::Scene, width: u16, height: u16) {
    let w = width.max(1);
    let h = height.max(1);
    if scene.width() == w && scene.height() == h {
        scene.reset();
    } else {
        scene.reset_and_resize(w, h);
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
    /// 图像超出设备允许的 2D 纹理尺寸。
    ImageTooLarge {
        /// 图像像素宽度。
        width: u32,
        /// 图像像素高度。
        height: u32,
        /// 当前设备的最大 2D 纹理边长。
        limit: u32,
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
            Self::ImageTooLarge {
                width,
                height,
                limit,
            } => write!(
                f,
                "image {width}x{height} exceeds the maximum texture size {limit}"
            ),
            Self::Render { message } => write!(f, "GPU rendering failed: {message}"),
        }
    }
}

impl Error for RenderError {}

/// 场景解析后的颜色字面值到 RGBA 字节。
///
/// 场景在样式解析时已把 class token 与 inline [`Color::Token`] 都展开为
/// [`Color::Literal`]；绘制不再按调色板分派语义角色。
///
/// # Panics
///
/// 未解析的颜色 token 到达绘制说明场景样式解析被绕过，是内部不变量错误。
pub(crate) fn resolve_color(color: Color) -> [u8; 4] {
    match color {
        Color::Literal(rgba) => rgba,
        Color::Token(token) => {
            unreachable!("scene style resolution expands color tokens before paint: {token:?}")
        }
        Color::TokenAlpha(token, percent) => {
            unreachable!(
                "scene style resolution expands alpha color tokens before paint: {token:?}/{percent}"
            )
        }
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
    fn high_contrast_maps_every_palette_field_to_a_system_color() {
        let palette = RenderPalette::from_theme(&Theme::high_contrast(COLORS))
            .expect("the built-in high-contrast theme covers every token");
        assert_eq!(palette.background, COLORS.window);
        assert_eq!(palette.surface, COLORS.window);
        assert_eq!(palette.control, COLORS.button_face);
        assert_eq!(palette.control_hover, COLORS.button_face);
        assert_eq!(palette.control_pressed, COLORS.button_face);
        assert_eq!(palette.accent, COLORS.highlight);
        assert_eq!(palette.accent_hover, COLORS.highlight);
        assert_eq!(palette.accent_pressed, COLORS.highlight);
        assert_eq!(palette.danger, COLORS.highlight);
        assert_eq!(palette.danger_hover, COLORS.highlight);
        assert_eq!(palette.ring, COLORS.highlight);
        assert_eq!(palette.ring_border, COLORS.highlight);
        assert_eq!(palette.text, COLORS.window_text);
        assert_eq!(palette.text_muted, COLORS.gray_text);
        assert_eq!(palette.text_inverse, COLORS.highlight_text);
        assert_eq!(palette.text_disabled, COLORS.gray_text);
        assert_eq!(palette.border, COLORS.window_frame);
        assert_eq!(palette.caret, COLORS.window_text);
        assert_eq!(palette.selection, [19, 20, 21, 80]);
        assert_eq!(palette.scrollbar_track, COLORS.button_face);
        assert_eq!(palette.scrollbar_thumb, COLORS.window_frame);
    }

    #[test]
    fn explicit_literal_colors_are_not_remapped_by_high_contrast() {
        let literal = [40, 41, 42, 43];
        assert_eq!(resolve_color(Color::Literal(literal)), literal);
    }

    #[test]
    fn the_light_theme_palette_follows_the_theme_roles() {
        let theme = Theme::light();
        let palette = RenderPalette::from_theme(&theme).expect("the light theme is complete");
        assert_eq!(
            palette.background,
            theme.color(ColorToken::Background).unwrap()
        );
        assert_eq!(palette.surface, theme.color(ColorToken::Surface).unwrap());
        assert_eq!(palette.control, theme.color(ColorToken::Muted).unwrap());
        assert_eq!(palette.text, theme.color(ColorToken::Foreground).unwrap());
        assert_eq!(palette.accent, theme.color(ColorToken::Primary).unwrap());
        let primary = theme.color(ColorToken::Primary).unwrap();
        assert_eq!(palette.selection, [primary[0], primary[1], primary[2], 80]);
        assert_eq!(palette.caret, theme.color(ColorToken::Foreground).unwrap());
        let fg = theme.color(ColorToken::Foreground).unwrap();
        let muted_fg = theme.color(ColorToken::MutedForeground).unwrap();
        assert_eq!(palette.scrollbar_track, [fg[0], fg[1], fg[2], 28]);
        assert_eq!(
            palette.scrollbar_thumb,
            [muted_fg[0], muted_fg[1], muted_fg[2], 190]
        );
    }

    #[test]
    fn the_dark_theme_palette_follows_the_theme_roles() {
        let palette =
            RenderPalette::from_theme(&Theme::dark()).expect("the dark theme is complete");
        assert_eq!(palette.background, [10, 10, 10, 255]);
        assert_eq!(palette.surface, [22, 22, 22, 255]);
        assert_eq!(palette.text, [250, 250, 250, 255]);
        assert_eq!(palette.accent, [229, 229, 229, 255]);
        assert_eq!(palette.selection, [229, 229, 229, 80]);
        assert_eq!(palette.scrollbar_track, [250, 250, 250, 32]);
        assert_eq!(palette.scrollbar_thumb, [161, 161, 161, 190]);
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
        set(ColorToken::Ring, [19, 20, 21, 255]);
        set(ColorToken::RingBorder, [20, 21, 22, 255]);

        let palette = RenderPalette::from_theme(&theme).expect("every mapped token is set");
        assert_eq!(theme.mode(), ThemeMode::Custom);
        assert_eq!(palette.background, [1, 1, 1, 255]);
        assert_eq!(palette.surface, [2, 2, 2, 255]);
        assert_eq!(palette.control, [7, 8, 9, 255]);
        assert_eq!(palette.text, [4, 5, 6, 255]);
        assert_eq!(palette.ring, [19, 20, 21, 255]);
        assert_eq!(palette.ring_border, [20, 21, 22, 255]);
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
