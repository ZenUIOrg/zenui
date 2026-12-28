//! GPU 渲染层：把 [`Scene`] 通过 `vello_gpu`/wgpu 画进任意 [`TextureView`]。
//!
//! 场景几何是逻辑像素；渲染时按 `Scene::viewport().scale()` 变换成物理像素。
//! 目标视图的格式与尺寸由 [`RenderTargetConfig`] 声明，视图必须匹配。绘制
//! 颜色来自场景携带的主题派生调色板（[`Scene::palette`]），渲染器不保存
//! 第二份调色板。

mod backdrop_graph;
mod backdrop_plan;
mod context;
pub(crate) mod filter_graph;
mod filter_pipeline;
mod filter_schedule;
mod mask_pipeline;
mod palette;
mod persistent;
pub(crate) mod sdf_atlas;
mod sdf_backdrop;
mod sdf_culling;
pub(crate) mod sdf_foreground;
mod sdf_opacity;
mod sdf_pipeline;
mod sdf_planner;
mod spandrel_lut;
mod vello_state;
mod wgpu_backend;
mod wgpu_conv;
mod wgpu_recorder;

pub use context::{GpuContext, ImageTextureStats, RenderError, RenderTargetConfig};
pub use palette::RenderPalette;
pub use persistent::PersistentTarget;
pub use sdf_atlas::rasterize_compositor_icon_bgra;
pub(crate) use sdf_planner::HybridVelloAction;
pub use wgpu_backend::{
    WgpuBackend, WgpuDevice, WgpuSurface, WgpuSurfaceFrame, adapter_info_from_wgpu,
};
pub use wgpu_conv::acquire_status_from_wgpu;
pub use wgpu_recorder::{WgpuCommandBuffer, WgpuCommandRecorder};

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use vello_gpu::{
    ClearSettings, RenderOptions, RenderSize, RenderTarget, TargetInit, TextureBindings, TextureId,
};
use wgpu::{CommandEncoder, Device, Queue, TextureView};
use zenui_gpu::{
    Extent3d, Origin3d, RenderDevice, TargetOpacityClass, TextureCopyOrigin, TextureDataLayout,
    TextureDescriptor as GpuTextureDescriptor, TextureFormat as GpuTextureFormat,
    TextureId as GpuTextureId, TextureUsages as GpuTextureUsages,
    TextureViewDescriptor as GpuTextureViewDescriptor, TextureViewId,
};
use zenui_style::Color;
pub use zenui_style::theme::HighContrastColors;

use crate::image::{ImageAsset, ImageHandle};
use crate::paint::PaintFrame;
use crate::paint::{PaintCache, PaintStats};
use crate::scene::Scene;

use self::wgpu_recorder::WgpuVelloBridge;

/// 图像纹理常驻缓存上限；超出时按最近最少使用驱逐非本帧纹理，避免长生命周期图片流泄漏显存。
const MAX_RESIDENT_IMAGE_TEXTURES: usize = 512;

/// 一份图像内容上传到当前设备后的纹理（析构时自动经 [`RenderDevice`] 释放句柄）。
///
/// 纹理与 `epoch` 绑定：渲染器实例拥有唯一的设备代际，条目只在同一代际内
/// 复用；设备丢失后宿主重建渲染器与 device，旧纹理随之失效。
struct CachedImageTexture {
    device: WgpuDevice,
    epoch: u64,
    last_used_frame: u64,
    texture: GpuTextureId,
    view_id: TextureViewId,
    raw_view: TextureView,
}

impl Drop for CachedImageTexture {
    fn drop(&mut self) {
        self.device.destroy_texture_view(self.view_id);
        self.device.destroy_texture(self.texture);
    }
}

/// 进程内的设备代际计数器；每个 [`GpuRenderer`] 实例拿到唯一代际。
static NEXT_DEVICE_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 持有原生 GPU SDF 管线与按需惰性初始化 `vello_gpu` 状态的渲染器；每次渲染完整重放 [`Scene`]。
///
/// 常规桌面 UI（矩形、圆角、边框、线性渐变、外阴影、单色字形、旋转矢量图标、非嵌套不透明度组与滚动条）
/// 完全由原生 SDF + `R8Unorm` 图集完成，永不触发 `vello_gpu` 着色器编译与资源分配；仅在命中图像、
/// 彩色字形、CSS `filter`/`backdrop-filter`/`mask`/`clip-path` 等复杂回退特性时按需初始化 `vello_gpu`。
pub struct GpuRenderer {
    /// 惰性初始化的 `vello_gpu` 渲染器、资源与场景编码缓冲（纯 SDF 应用保持 `None`）。
    vello: Option<vello_state::VelloState>,
    /// 非持久直接目标使用的精确尺寸深度视图（按需懒分配，避免窗口拖拽缩放时为持久路径白建深度纹理）。
    depth: Option<(u16, u16, TextureView)>,
    config: RenderTargetConfig,
    backend: WgpuDevice,
    /// 本实例的设备代际；纹理缓存条目必须与它相同才可复用。
    epoch: u64,
    images: HashMap<u64, CachedImageTexture>,
    seen_images: HashSet<u64>,
    image_frame_seq: u64,
    image_uploads: u64,
    /// 按需初始化的统一 WGSL 效果/滤镜后处理管线与离屏纹理池（无滤镜帧保持 `None`）。
    filter_pipelines: Option<filter_pipeline::FilterPipelines>,
    /// 共享 `R8Unorm` 掩码图集与隔离不透明度离屏池（声明在 `sdf_pipelines` 之前，确保析构时子 `BindGroupId` 先于父 `BindSlotLayoutId` 销毁）。
    sdf_atlas: sdf_atlas::SdfMaskAtlas,
    sdf_opacity: sdf_opacity::SdfOpacityScratch,
    /// 原生 GPU 实例化 SDF 管线与复用规划缓冲。
    sdf_pipelines: Option<sdf_pipeline::SdfPipelines>,
    sdf_batches: sdf_pipeline::SdfBatchBuffers,
    sdf_scratch: sdf_planner::SdfPlannerScratch,
    /// 最近一帧通过原生 SDF 管线绘制的实例统计 `(quads, shadows)`、精灵数、合批绘制段数与过绘剔除计数（用于诊断与测试验证）。
    last_sdf_stats: (u32, u32),
    last_sdf_sprites: u32,
    last_sdf_draw_runs: u32,
    last_cmdc_culled: u32,
    last_shadow_ring_skipped: u32,
}

impl GpuRenderer {
    /// 为目标配置创建渲染器；视图必须与该配置的格式和尺寸一致。
    pub fn new(context: &GpuContext, config: RenderTargetConfig) -> Self {
        Self::from_backend_device(context.backend_device().clone(), config)
    }

    /// 用已有的后端无关 [`WgpuDevice`] 创建渲染器。
    ///
    /// 构造期不初始化 `vello_gpu`，纯 SDF 页面冷启动零 Vello 着色器编译与零 4 MiB+ 图集分配。
    pub fn from_backend_device(backend: WgpuDevice, config: RenderTargetConfig) -> Self {
        Self {
            vello: None,
            depth: None,
            config,
            backend,
            epoch: NEXT_DEVICE_EPOCH.fetch_add(1, Ordering::Relaxed),
            images: HashMap::new(),
            seen_images: HashSet::new(),
            image_frame_seq: 0,
            image_uploads: 0,
            filter_pipelines: None,
            sdf_pipelines: None,
            sdf_atlas: sdf_atlas::SdfMaskAtlas::new(),
            sdf_opacity: sdf_opacity::SdfOpacityScratch::new(),
            sdf_batches: sdf_pipeline::SdfBatchBuffers::default(),
            sdf_scratch: sdf_planner::SdfPlannerScratch::default(),
            last_sdf_stats: (0, 0),
            last_sdf_sprites: 0,
            last_sdf_draw_runs: 0,
            last_cmdc_culled: 0,
            last_shadow_ring_skipped: 0,
        }
    }

    /// 用已有的 device/queue 创建渲染器；surface 宿主可复用它的适配器。
    ///
    /// 构造期不初始化 `vello_gpu`，纯 SDF 页面冷启动零 Vello 着色器编译与零 4 MiB+ 图集分配。
    pub fn from_parts(device: &Device, queue: &Queue, config: RenderTargetConfig) -> Self {
        Self::from_backend_device(
            WgpuDevice::from_raw_parts(device.clone(), queue.clone(), None),
            config,
        )
    }

    /// 获取本渲染器绑定的 [`WgpuDevice`]（实现 [`zenui_gpu::RenderDevice`]）。
    pub const fn backend_device(&self) -> &WgpuDevice {
        &self.backend
    }

    /// 诊断查询：`vello_gpu` 后端是否已被本渲染器按需惰性初始化（纯 SDF 页面应为 `false`）。
    pub const fn vello_initialized(&self) -> bool {
        self.vello.is_some()
    }

    /// 调整目标尺寸或格式；格式不变时复用已有的渲染管线与离屏纹理池，
    /// 仅在格式变更时释放受格式影响的管线对象（惰性等待下次实际需要再重建）。
    pub fn resize(&mut self, config: RenderTargetConfig) {
        if self.config.format != config.format {
            self.vello = None;
            self.depth = None;
            self.sdf_opacity.clear_for_format_change();
        }
        let next_gpu_fmt = config.gpu_format();
        if let Some(pipes) = self.filter_pipelines.as_mut()
            && pipes.format() != next_gpu_fmt
        {
            self.filter_pipelines = None;
        }
        if let Some(sdf) = self.sdf_pipelines.as_mut()
            && sdf.format() != next_gpu_fmt
        {
            // 先释放引用旧 `atlas_bgl` / `layer_bgl` 的子绑定组，再销毁 `SdfPipelines`。
            self.sdf_atlas.clear_gpu_for_layout_change();
            self.sdf_opacity.clear_for_format_change();
            self.sdf_pipelines = None;
        }
        self.last_sdf_stats = (0, 0);
        self.last_sdf_sprites = 0;
        self.last_sdf_draw_runs = 0;
        self.last_cmdc_culled = 0;
        self.last_shadow_ring_skipped = 0;
        self.config = config;
    }

    /// 返回最近一帧原生 GPU SDF 管线发出的 `(quads, shadows)` 实例数（诊断与回归验证用）。
    pub const fn last_sdf_instance_counts(&self) -> (u32, u32) {
        self.last_sdf_stats
    }

    /// 返回最近一帧原生 GPU SDF `R8Unorm` 精灵管线发出的字形/图标实例数（诊断与回归验证用）。
    pub const fn last_sdf_sprite_count(&self) -> u32 {
        self.last_sdf_sprites
    }

    /// 返回最近一帧原生 GPU SDF 经 CDBR 合批后的 `SdfDrawRun` 总段数（诊断与回归验证用）。
    pub const fn last_sdf_draw_run_count(&self) -> u32 {
        self.last_sdf_draw_runs
    }

    /// 返回最近一帧 CMDC（512 B 不透明支配剔除）剔除的被遮挡原语数（诊断与回归验证用）。
    pub const fn last_cmdc_culled_draws(&self) -> u32 {
        self.last_cmdc_culled
    }

    /// 返回最近一帧主目标局部更新中由阴影环脏区谓词跳过的外阴影数（诊断与回归验证用）。
    pub const fn last_shadow_ring_skipped(&self) -> u32 {
        self.last_shadow_ring_skipped
    }

    /// 执行统一三阶段混合绘制（`Pre-SDF -> Optional Single Vello -> Post-SDF`），供全帧与非纯 SDF 局部编码共用。
    ///
    /// - 当 `preplanned` 已由调用方规划时直接复用，避免重复遍历展示列表；
    /// - 纯 SDF 帧（`!plan.any_vello_work`）跳过 `vello_gpu` 惰性初始化与编码；
    /// - 混合 SDF 帧下不透明背景/边框已由 SDF 管线绘制，Vello 传入 `depth_view: None` 跳过深度缓冲开销。
    #[allow(clippy::too_many_arguments)]
    fn execute_hybrid_target<R: WgpuVelloBridge>(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        device_max: u32,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        preplanned: Option<Option<sdf_planner::HybridPlan>>,
        bindings: &TextureBindings,
        target_view_id: TextureViewId,
        raw_target_view: &TextureView,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        allow_fallback_depth: bool,
        recorder: &mut R,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<u64, RenderError> {
        let empty_backdrops = HashMap::new();
        let gpu_fmt = self.config.gpu_format();
        let hybrid = match preplanned {
            Some(existing) => existing,
            None => {
                self.sdf_atlas.begin_frame();
                sdf_planner::plan_hybrid_frame(
                    frame,
                    scale,
                    palette,
                    (self.config.width, self.config.height),
                    device_max,
                    gpu_fmt,
                    resolved_filters,
                    partial,
                    false,
                    &mut self.sdf_atlas,
                    &mut self.sdf_opacity,
                    &mut self.sdf_scratch,
                    &mut self.sdf_batches,
                )
            }
        };

        let use_sdf_path = hybrid.is_some_and(|p| {
            !p.any_vello_work || self.sdf_batches.has_pre() || self.sdf_batches.has_post()
        });
        let Some(plan) = hybrid.filter(|_| use_sdf_path) else {
            self.last_sdf_stats = (0, 0);
            self.last_sdf_sprites = 0;
            self.last_sdf_draw_runs = 0;
            self.last_cmdc_culled = 0;
            self.last_shadow_ring_skipped = 0;
            self.sdf_opacity.note_idle_frame();
            let vello = self
                .vello
                .get_or_insert_with(|| vello_state::VelloState::new(&self.backend, self.config));
            let fallback_depth = if allow_fallback_depth && partial.is_none() {
                let depth_w = u16::try_from(target_tex_size.0).unwrap_or(self.config.width);
                let depth_h = u16::try_from(target_tex_size.1).unwrap_or(self.config.height);
                Some(ensure_depth_view_with(
                    &mut self.depth,
                    &vello.renderer,
                    depth_w,
                    depth_h,
                ))
            } else {
                None
            };
            reset_vello_scene(&mut vello.main_scene, self.config.width, self.config.height);
            let encoded = {
                let mut sink =
                    crate::paint::VelloPaintSink::new(&mut vello.main_scene, &mut vello.resources);
                match partial {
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
                        &mut sink,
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
                        &mut sink,
                    )?,
                }
            };
            *glyph_fallbacks += encoded.glyph_fallbacks;
            let mut options = RenderOptions::default();
            options.target_init = TargetInit::Clear(ClearSettings::Viewport {
                color: crate::paint::color(palette.background),
            });
            vello
                .renderer
                .render(
                    &vello.main_scene,
                    &mut vello.resources,
                    recorder.raw_encoder_mut(),
                    RenderTarget {
                        view: raw_target_view,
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
        self.last_sdf_sprites = self.sdf_batches.total_sprites();
        self.last_sdf_draw_runs = self.sdf_batches.draw_run_count();
        self.last_cmdc_culled = plan.culling_stats.cmdc_culled_draws;
        self.last_shadow_ring_skipped = plan.culling_stats.shadow_ring_skipped;
        let sdf = self
            .sdf_pipelines
            .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
        let atlas_bg = if self.sdf_batches.total_sprites() > 0 {
            self.sdf_atlas.flush_to_gpu(&self.backend, sdf.atlas_bgl())
        } else {
            self.sdf_atlas.bind_group()
        };
        let opacity_gpu = if self.sdf_batches.has_opacity()
            && let Some(req_size) = plan.opacity_tex_size
        {
            self.sdf_opacity
                .ensure_gpu(&self.backend, gpu_fmt, sdf.layer_bgl(), req_size)
        } else {
            self.sdf_opacity.note_idle_frame();
            None
        };
        let opacity_size = opacity_gpu.map(|(_, _, sz)| sz);
        sdf.upload_frame(
            target_tex_size,
            palette.background,
            opacity_size,
            false,
            &self.sdf_batches,
        );

        // Phase 0: 离屏纯 SDF 隔离不透明度预渲染（单次透明清屏 RenderPass）。
        if let Some((op_view, _, _)) = opacity_gpu {
            sdf.encode_opacity_pass(recorder, op_view, &self.sdf_batches.opacity_runs, atlas_bg);
        }
        let layer_bg = opacity_gpu.map(|(_, bg, _)| bg);

        let bg_clear = sdf_pipeline::premul_clear_color(palette.background);
        let has_pre = self.sdf_batches.has_pre();
        let has_post = self.sdf_batches.has_post();

        // Phase 1: Pre-SDF（若存在，或空纯 SDF 帧仅清屏，均随本 Pass 完成清屏，零额外 Vello 唤醒）。
        let pre_handles_clear = has_pre || (!has_post && !plan.any_vello_work);
        if pre_handles_clear {
            sdf.encode_runs(
                recorder,
                target_view_id,
                opacity_class,
                Some(bg_clear),
                &self.sdf_batches.pre_runs,
                atlas_bg,
                layer_bg,
            );
        }

        // Phase 2: 唯一一次 Vello 编码与渲染（若整帧纯 SDF 则完全不初始化、不调用 Vello）。
        let ops_encoded = if plan.any_vello_work {
            let vello = self
                .vello
                .get_or_insert_with(|| vello_state::VelloState::new(&self.backend, self.config));
            reset_vello_scene(&mut vello.main_scene, self.config.width, self.config.height);
            let encoded = {
                let mut sink =
                    crate::paint::VelloPaintSink::new(&mut vello.main_scene, &mut vello.resources);
                match partial {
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
                        &mut sink,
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
                        &mut sink,
                    )?,
                }
            };
            *glyph_fallbacks += encoded.glyph_fallbacks;
            let mut options = RenderOptions::default();
            options.target_init = if pre_handles_clear {
                TargetInit::SrcOver
            } else {
                TargetInit::Clear(ClearSettings::Viewport {
                    color: crate::paint::color(palette.background),
                })
            };
            vello
                .renderer
                .render(
                    &vello.main_scene,
                    &mut vello.resources,
                    recorder.raw_encoder_mut(),
                    RenderTarget {
                        view: raw_target_view,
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
            plan.pure_sdf_ops_count
        };

        // Phase 3: Post-SDF（叠加在 Vello 之上的顶层元素；若既无 Pre 也无 Vello 则附带清屏）。
        if has_post {
            let post_clear = (!pre_handles_clear && !plan.any_vello_work).then_some(bg_clear);
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            let atlas_bg = self.sdf_atlas.bind_group();
            let layer_bg = if self.sdf_batches.has_opacity()
                && let Some(req_size) = plan.opacity_tex_size
            {
                self.sdf_opacity
                    .ensure_gpu(&self.backend, gpu_fmt, sdf.layer_bgl(), req_size)
                    .map(|(_, bg, _)| bg)
            } else {
                None
            };
            sdf.encode_runs(
                recorder,
                target_view_id,
                opacity_class,
                post_clear,
                &self.sdf_batches.post_runs,
                atlas_bg,
                layer_bg,
            );
        }

        Ok(ops_encoded)
    }

    /// 经后端无关 [`TextureViewId`] 与 [`WgpuCommandRecorder`] 编码完整帧；调用方负责 `finish_recorder` 与 `submit`。
    pub fn render_with_recorder(
        &mut self,
        scene: &Scene,
        target: TextureViewId,
        recorder: &mut WgpuCommandRecorder,
    ) -> Result<(), RenderError> {
        let mut paint = PaintCache::new();
        self.render_prepared_with_recorder(scene, &mut paint, target, recorder)
            .map(|_| ())
    }

    /// 经后端无关 [`TextureViewId`] 与 [`WgpuCommandRecorder`] 用保留绘制记录编码完整帧。
    pub fn render_prepared_with_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        target: TextureViewId,
        recorder: &mut WgpuCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_with_omissions_recorder(scene, paint, &[], target, recorder)
    }

    /// 经后端无关 [`TextureViewId`] 与 [`WgpuCommandRecorder`] 编码完整帧，跳过 `omitted_items`。
    pub fn render_prepared_with_omissions_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        target: TextureViewId,
        recorder: &mut WgpuCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_with_omissions_inner(scene, paint, omitted_items, target, recorder)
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
        self.render_prepared_with_omissions(scene, paint, &[], target, encoder)
    }

    /// 用窗口保留的绘制记录编码完整帧，并跳过已交由原生硬件合成器绘制的 `omitted_items`。
    pub fn render_prepared_with_omissions(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        target: &TextureView,
        encoder: &mut CommandEncoder,
    ) -> Result<PaintStats, RenderError> {
        // 声明顺序确保 `recorder` 先于 `adopted` 结束并释放，随后再回收临时视图句柄。
        // 无论内部是否返回 `Err`，都先调用 `finish_borrowed()` 校验无未闭合通道并消费锁存错误，避免调试期 `Drop` 误触发断言。
        let adopted = self.backend.adopt_external_view(target);
        let mut recorder = self.backend.borrow_recorder(encoder);
        let res = self.render_prepared_with_omissions_inner(
            scene,
            paint,
            omitted_items,
            adopted.id(),
            &mut recorder,
        );
        let finish = recorder.finish_borrowed();
        let stats = res?;
        finish.map_err(|error| RenderError::Render {
            message: error.to_string(),
        })?;
        Ok(stats)
    }

    fn render_prepared_with_omissions_inner<R: WgpuVelloBridge>(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        target_view_id: TextureViewId,
        recorder: &mut R,
    ) -> Result<PaintStats, RenderError> {
        let mut stats = paint.prepare_with_omissions(scene, omitted_items);
        let frame = paint.frame().ok_or_else(|| RenderError::Render {
            message: String::from("the paint cache has no prepared frame"),
        })?;
        let raw_target = self
            .backend
            .raw_texture_view(target_view_id)
            .ok_or_else(|| RenderError::Render {
                message: format!("unknown target texture view id {}", target_view_id.raw()),
            })?;
        let target_tex = raw_target.texture();
        let expected_fmt = self.config.format();
        if target_tex.format() != expected_fmt {
            return Err(RenderError::Render {
                message: format!(
                    "target texture format {:?} does not match renderer config format {:?}",
                    target_tex.format(),
                    expected_fmt
                ),
            });
        }
        let target_tex_size = (target_tex.width(), target_tex.height());
        let palette = frame.palette;
        let gpu_fmt = self.config.gpu_format();
        // 绑定只包含本帧实际绘制的图像；占位与不可见元素不上传纹理。
        let mut bindings = self.sync_image_textures(frame)?;
        let device_max = self
            .backend
            .capabilities()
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
            self.last_sdf_sprites = 0;
            self.last_sdf_draw_runs = 0;
            self.last_cmdc_culled = 0;
            self.last_shadow_ring_skipped = 0;
            self.sdf_opacity.note_idle_frame();
            let vello = self
                .vello
                .get_or_insert_with(|| vello_state::VelloState::new(&self.backend, self.config));
            let depth_w = u16::try_from(target_tex_size.0).unwrap_or(self.config.width);
            let depth_h = u16::try_from(target_tex_size.1).unwrap_or(self.config.height);
            let depth_view =
                ensure_depth_view_with(&mut self.depth, &vello.renderer, depth_w, depth_h);
            let encoded = backdrop_graph::render_frame_with_backdrops(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scene.viewport().scale(),
                frame,
                target_view_id,
                None,
                &raw_target,
                Some(&depth_view),
                recorder,
                &mut vello.renderer,
                &mut vello.resources,
                &mut self.filter_pipelines,
                &mut bindings,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(encoded.glyph_fallbacks);
            stats.set_ops_encoded(encoded.ops_encoded, false);
            return Ok(stats);
        }

        let resolved_filters = if filter_graph::frame_has_active_filters(frame) {
            let vello = self
                .vello
                .get_or_insert_with(|| vello_state::VelloState::new(&self.backend, self.config));
            filter_graph::execute_filter_graph(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scene.viewport().scale(),
                frame,
                None,
                &mut vello.renderer,
                &mut vello.resources,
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
            device_max,
            (max_filter_w, max_filter_h),
            &resolved_filters,
            None,
            None,
            &bindings,
            target_view_id,
            &raw_target,
            target_tex_size,
            TargetOpacityClass::OpaqueScanout,
            true,
            recorder,
            &mut glyph_fallbacks,
            &mut tile_budget,
        )?;
        stats.set_glyph_fallbacks(glyph_fallbacks);
        stats.set_ops_encoded(ops_encoded, false);
        Ok(stats)
    }

    /// 经后端无关 [`WgpuCommandRecorder`] 使用事务性持久目标 [`PersistentTarget`] 编码本帧。
    pub fn render_prepared_persistent_with_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        persistent: &mut PersistentTarget,
        recorder: &mut WgpuCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_persistent_with_omissions_recorder(
            scene,
            paint,
            &[],
            persistent,
            recorder,
        )
    }

    /// 经后端无关 [`WgpuCommandRecorder`] 使用事务性持久目标编码本帧，并跳过 `omitted_items`。
    pub fn render_prepared_persistent_with_omissions_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        persistent: &mut PersistentTarget,
        recorder: &mut WgpuCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_persistent_with_omissions_inner(
            scene,
            paint,
            omitted_items,
            persistent,
            recorder,
        )
    }

    /// 用事务性持久目标 [`PersistentTarget`] 编码本帧：前置条件全部满足时走 damage-closed 局部编码：
    /// - 纯 SDF 局部帧（`!any_vello_work` 且无活跃滤镜）：直接在持久目标上通过单次硬件裁剪
    ///   `LoadOp::Load` `RenderPass`（`encode_runs_scissored`）原位清屏并重放，零 `scratch_texture`
    ///   分配、零 `copy_texture_to_texture`、零 Vello 唤醒；
    /// - 含 Vello/滤镜的局部帧：在暂存纹理上以硬件 `LoadOp::Clear` 光栅化受影响条目并拷回持久纹理；
    /// - 否则无缝回退整帧渲染。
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
        self.render_prepared_persistent_with_omissions(scene, paint, &[], persistent, encoder)
    }

    /// 用事务性持久目标编码本帧，并跳过已交由原生硬件合成器绘制的 `omitted_items`。
    pub fn render_prepared_persistent_with_omissions(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        persistent: &mut PersistentTarget,
        encoder: &mut CommandEncoder,
    ) -> Result<PaintStats, RenderError> {
        let mut recorder = self.backend.borrow_recorder(encoder);
        let res = self.render_prepared_persistent_with_omissions_inner(
            scene,
            paint,
            omitted_items,
            persistent,
            &mut recorder,
        );
        let finish = recorder.finish_borrowed();
        let stats = res?;
        finish.map_err(|error| RenderError::Render {
            message: error.to_string(),
        })?;
        Ok(stats)
    }

    fn render_prepared_persistent_with_omissions_inner<R: WgpuVelloBridge>(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        persistent: &mut PersistentTarget,
        recorder: &mut R,
    ) -> Result<PaintStats, RenderError> {
        let mut stats = paint.prepare_with_omissions(scene, omitted_items);
        let frame = paint.frame().ok_or_else(|| RenderError::Render {
            message: String::from("the paint cache has no prepared frame"),
        })?;
        let palette = frame.palette;
        let scale = scene.viewport().scale();
        let gpu_fmt = self.config.gpu_format();
        let persistent_view_id = persistent.ensure_compatible_for_epoch(
            &self.backend,
            self.epoch,
            self.config.width,
            self.config.height,
            gpu_fmt,
            scale,
            palette,
        );
        let persistent_tex_size = persistent.alloc_size();
        let effective_damage = persistent.effective_damage(stats.damage(), scene.viewport());
        // 在任何 GPU 编码或提交前先登记未提交脏区，确保中途出错或跳过提交时绝不丢脏。
        persistent.note_uncommitted(stats.damage(), scene.viewport());

        let can_try_partial = persistent.is_valid() && !stats.full_rebuild();
        if can_try_partial && effective_damage.is_empty() {
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            self.sdf_opacity.note_idle_frame();
            persistent.note_scratch_unused();
            self.last_sdf_stats = (0, 0);
            self.last_sdf_sprites = 0;
            self.last_sdf_draw_runs = 0;
            self.last_cmdc_culled = 0;
            self.last_shadow_ring_skipped = 0;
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
            .backend
            .capabilities()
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
                let vello = self.vello.get_or_insert_with(|| {
                    vello_state::VelloState::new(&self.backend, self.config)
                });
                filter_graph::execute_filter_graph(
                    &self.backend,
                    gpu_fmt,
                    (self.config.width, self.config.height),
                    (max_filter_w, max_filter_h),
                    scale,
                    frame,
                    Some(&plan.active_filter_spans),
                    &mut vello.renderer,
                    &mut vello.resources,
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

            // 先执行混合规划再决定是否分配 `scratch_texture`：纯 SDF 局部帧直接在 `persistent`
            // 纹理上执行硬件裁剪清屏 + SDF 重放，零暂存纹理、零拷贝、零 Vello 唤醒。
            self.sdf_atlas.begin_frame();
            let hybrid = sdf_planner::plan_hybrid_frame(
                frame,
                scale,
                palette,
                (self.config.width, self.config.height),
                device_max,
                gpu_fmt,
                &resolved_filters,
                Some(&plan),
                resolved_filters.is_empty(),
                &mut self.sdf_atlas,
                &mut self.sdf_opacity,
                &mut self.sdf_scratch,
                &mut self.sdf_batches,
            );

            if resolved_filters.is_empty()
                && let Some(h) = hybrid
                && !h.any_vello_work
            {
                self.last_sdf_stats = (
                    self.sdf_batches.total_quads(),
                    self.sdf_batches.total_shadows(),
                );
                self.last_sdf_sprites = self.sdf_batches.total_sprites();
                self.last_sdf_draw_runs = self.sdf_batches.draw_run_count();
                self.last_cmdc_culled = h.culling_stats.cmdc_culled_draws;
                self.last_shadow_ring_skipped = h.culling_stats.shadow_ring_skipped;
                persistent.note_scratch_unused();
                let sdf = self
                    .sdf_pipelines
                    .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
                let atlas_bg = if self.sdf_batches.total_sprites() > 0 {
                    self.sdf_atlas.flush_to_gpu(&self.backend, sdf.atlas_bgl())
                } else {
                    self.sdf_atlas.bind_group()
                };
                let opacity_gpu = if self.sdf_batches.has_opacity()
                    && let Some(req_size) = h.opacity_tex_size
                {
                    self.sdf_opacity
                        .ensure_gpu(&self.backend, gpu_fmt, sdf.layer_bgl(), req_size)
                } else {
                    self.sdf_opacity.note_idle_frame();
                    None
                };
                let opacity_size = opacity_gpu.map(|(_, _, sz)| sz);
                sdf.upload_frame(
                    persistent_tex_size,
                    palette.background,
                    opacity_size,
                    true,
                    &self.sdf_batches,
                );
                if let Some((op_view, _, _)) = opacity_gpu {
                    sdf.encode_opacity_pass(
                        recorder,
                        op_view,
                        &self.sdf_batches.opacity_runs,
                        atlas_bg,
                    );
                }
                let layer_bg = opacity_gpu.map(|(_, bg, _)| bg);
                let clear_rects: Vec<[u32; 4]> = plan
                    .clear_rects
                    .iter()
                    .filter_map(|r| {
                        let w = u32::from(r.x1.saturating_sub(r.x0));
                        let h = u32::from(r.y1.saturating_sub(r.y0));
                        (w > 0 && h > 0).then_some([u32::from(r.x0), u32::from(r.y0), w, h])
                    })
                    .collect();
                sdf.encode_runs_scissored(
                    recorder,
                    persistent_view_id,
                    TargetOpacityClass::OpaqueScanout,
                    &clear_rects,
                    &self.sdf_batches.pre_runs,
                    &self.sdf_batches.post_runs,
                    atlas_bg,
                    layer_bg,
                );
                stats.set_glyph_fallbacks(0);
                stats.set_ops_encoded(h.pure_sdf_ops_count, true);
                return Ok(stats);
            }

            let (_scratch_id, scratch_view_id, scratch_raw_ref) =
                persistent.ensure_scratch(&self.backend);
            let scratch_raw = scratch_raw_ref.clone();
            let ops_encoded = self.execute_hybrid_target(
                frame,
                scale,
                palette,
                device_max,
                (max_filter_w, max_filter_h),
                &resolved_filters,
                Some(&plan),
                Some(hybrid),
                &bindings,
                scratch_view_id,
                &scratch_raw,
                persistent_tex_size,
                TargetOpacityClass::AlphaBearing,
                false,
                recorder,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(glyph_fallbacks);
            stats.set_ops_encoded(ops_encoded, true);

            if let Some((scratch_tex_id, target_tex_id)) = persistent.scratch_and_target_ids() {
                for rect in &plan.clear_rects {
                    let w = u32::from(rect.x1.saturating_sub(rect.x0));
                    let h = u32::from(rect.y1.saturating_sub(rect.y0));
                    if w == 0 || h == 0 {
                        continue;
                    }
                    let origin = Origin3d::d2(u32::from(rect.x0), u32::from(rect.y0));
                    recorder.copy_texture_region(
                        TextureCopyOrigin {
                            texture: scratch_tex_id,
                            mip_level: 0,
                            origin,
                        },
                        TextureCopyOrigin {
                            texture: target_tex_id,
                            mip_level: 0,
                            origin,
                        },
                        Extent3d::d2(w, h),
                    );
                }
            }
            return Ok(stats);
        }

        // 任一局部编码前置条件未满足：全帧重建写入持久目标。
        let target_raw = persistent
            .view()
            .expect("ensure_compatible initialized view")
            .clone();
        if filter_graph::frame_has_active_backdrops(frame) {
            self.last_sdf_stats = (0, 0);
            self.last_sdf_sprites = 0;
            self.last_sdf_draw_runs = 0;
            self.last_cmdc_culled = 0;
            self.last_shadow_ring_skipped = 0;
            self.sdf_opacity.note_idle_frame();
            let vello = self
                .vello
                .get_or_insert_with(|| vello_state::VelloState::new(&self.backend, self.config));
            let persistent_depth = persistent.ensure_depth_view(&self.backend).clone();
            let encoded = backdrop_graph::render_frame_with_backdrops(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scale,
                frame,
                persistent_view_id,
                persistent.texture_id(),
                &target_raw,
                Some(&persistent_depth),
                recorder,
                &mut vello.renderer,
                &mut vello.resources,
                &mut self.filter_pipelines,
                &mut bindings,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(encoded.glyph_fallbacks);
            stats.set_ops_encoded(encoded.ops_encoded, false);
            return Ok(stats);
        }

        let resolved_filters = if filter_graph::frame_has_active_filters(frame) {
            let vello = self
                .vello
                .get_or_insert_with(|| vello_state::VelloState::new(&self.backend, self.config));
            filter_graph::execute_filter_graph(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scale,
                frame,
                None,
                &mut vello.renderer,
                &mut vello.resources,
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
            device_max,
            (max_filter_w, max_filter_h),
            &resolved_filters,
            None,
            None,
            &bindings,
            persistent_view_id,
            &target_raw,
            persistent_tex_size,
            TargetOpacityClass::OpaqueScanout,
            true,
            recorder,
            &mut glyph_fallbacks,
            &mut tile_budget,
        )?;
        stats.set_glyph_fallbacks(glyph_fallbacks);
        stats.set_ops_encoded(ops_encoded, false);
        Ok(stats)
    }
}

/// 确保非持久直接目标的深度视图与目标纹理尺寸严格一致（拆借槽位以配合惰性 `VelloState`）。
fn ensure_depth_view_with(
    depth_slot: &mut Option<(u16, u16, TextureView)>,
    renderer: &vello_gpu::Renderer,
    width: u16,
    height: u16,
) -> TextureView {
    let matches = depth_slot
        .as_ref()
        .is_some_and(|(w, h, _)| *w == width && *h == height);
    if !matches {
        let view = renderer.create_depth_texture_view(&RenderSize { width, height });
        *depth_slot = Some((width, height, view));
    }
    depth_slot
        .as_ref()
        .expect("depth view initialized")
        .2
        .clone()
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
            return Ok(cached.raw_view.clone());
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
        let limit = self.backend.capabilities().max_texture_dimension_2d;
        if handle.width() > limit || handle.height() > limit {
            return Err(RenderError::ImageTooLarge {
                width: handle.width(),
                height: handle.height(),
                limit,
            });
        }
        let texture = self
            .backend
            .create_texture(&GpuTextureDescriptor::d2(
                Some("zenui image texture"),
                handle.width(),
                handle.height(),
                GpuTextureFormat::Rgba8Unorm,
                GpuTextureUsages::TEXTURE_BINDING | GpuTextureUsages::COPY_DST,
            ))
            .map_err(|error| RenderError::Render {
                message: error.to_string(),
            })?;
        // 规范化像素是行紧凑的 RGBA8；`write_texture_region` 不要求 256 字节行对齐。
        if let Err(error) = self.backend.write_texture_region(
            TextureCopyOrigin {
                texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            asset.pixels(),
            TextureDataLayout {
                offset: 0,
                bytes_per_row: handle.width() * 4,
                rows_per_image: Some(handle.height()),
            },
            Extent3d::d2(handle.width(), handle.height()),
        ) {
            self.backend.destroy_texture(texture);
            return Err(RenderError::Render {
                message: error.to_string(),
            });
        }
        let view_id = match self
            .backend
            .create_texture_view(texture, &GpuTextureViewDescriptor::default())
        {
            Ok(v) => v,
            Err(error) => {
                self.backend.destroy_texture(texture);
                return Err(RenderError::Render {
                    message: error.to_string(),
                });
            }
        };
        let raw_view = self
            .backend
            .raw_texture_view(view_id)
            .expect("image texture raw view");
        self.images.insert(
            handle.id(),
            CachedImageTexture {
                device: self.backend.clone(),
                epoch: self.epoch,
                last_used_frame: cur_seq,
                texture,
                view_id,
                raw_view: raw_view.clone(),
            },
        );
        self.image_uploads += 1;
        Ok(raw_view)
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
