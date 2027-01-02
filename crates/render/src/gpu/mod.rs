//! GPU 渲染层：把 [`Scene`] 经原生解析 SDF、Tier-1 内联 `SparseStrips` 与隔离混合层管线画进任意 [`TextureViewId`]。
//!
//! 场景几何是逻辑像素；渲染时按 `Scene::viewport().scale()` 变换成物理像素。
//! 目标视图的格式与尺寸由 [`RenderTargetConfig`] 声明，视图必须匹配。绘制
//! 颜色来自场景携带的主题派生调色板（[`Scene::palette`]），渲染器不保存
//! 第二份调色板。

pub mod aot_shaders;
mod atlas_pool;
#[cfg(feature = "effects")]
mod backdrop_graph;
#[cfg(feature = "effects")]
mod backdrop_plan;
mod clip_chain;
mod clip_mask;
mod color_glyph;
mod context;
mod early_z;
mod external_surface;
#[cfg(feature = "effects")]
pub(crate) mod filter_graph;
#[cfg(feature = "effects")]
mod filter_pipeline;
#[cfg(any(feature = "effects", feature = "shadows"))]
mod filter_resources;
#[cfg(feature = "effects")]
mod filter_schedule;
mod glyph_outline;
mod half_float;
#[cfg(feature = "infinite-canvas")]
pub mod infinite_canvas;
mod isolation_layer;
#[cfg(feature = "effects")]
mod mask_pipeline;
mod mip_downsample;
mod native_dispatch;
mod native_paint_sink;
mod native_vector_engine;
#[cfg(feature = "optical-material")]
mod optical_material;
mod output_pass;
mod persistent;
mod scroll_blit;
pub(crate) mod sdf_atlas;
mod sdf_backdrop;
mod sdf_culling;
pub(crate) mod sdf_foreground;
mod sdf_image;
mod sdf_opacity;
mod sdf_pipeline;
mod sdf_planner;
mod sdf_quad_affine;
#[cfg(feature = "slug-text")]
mod slug_text;
#[cfg(not(feature = "slug-text"))]
#[path = "slug_text_stub.rs"]
mod slug_text;
#[cfg(feature = "shadows")]
mod spandrel_lut;
mod sparse_strips;
#[cfg(not(windows))]
mod wgpu_backend;
#[cfg(not(windows))]
mod wgpu_conv;
#[cfg(not(windows))]
mod wgpu_recorder;

pub use context::{GpuContext, ImageTextureStats, RenderError, RenderTargetConfig};
pub use early_z::{EarlyZPolicy, EarlyZStats, MAX_EARLY_Z_OCCLUDERS, early_z_depth_for_rank};
pub use external_surface::ExternalSurfaceDraw;
#[cfg(feature = "optical-material")]
pub use optical_material::{
    KawaseLevelPlan, MAX_KAWASE_LEVELS, OpticalMaterialSpec, PhaseLockedLevel,
    build_phase_locked_pyramid, kawase_level_plan, optical_safe_gutter_px,
};
pub use output_pass::OutputPassParams;
pub use persistent::PersistentTarget;
pub use sdf_atlas::rasterize_compositor_icon_bgra;
pub(crate) use sdf_planner::HybridVelloAction;

pub use crate::palette::RenderPalette;
pub(crate) use crate::palette::resolve_color;

/// 当前目标平台默认原生 GPU 后端类型（Windows 为 `zenui-dx12`，非 Windows 过渡期为 `WgpuBackend`）。
#[cfg(windows)]
pub type PlatformBackend = zenui_dx12::Dx12Backend;
/// 当前目标平台默认原生 GPU 设备类型（Windows 为 `zenui-dx12::Dx12Device`）。
#[cfg(windows)]
pub type PlatformDevice = zenui_dx12::Dx12Device;
/// 当前目标平台默认原生命令录制器类型（Windows 为 `zenui-dx12::Dx12CommandRecorder`）。
#[cfg(windows)]
pub type PlatformCommandRecorder = zenui_dx12::Dx12CommandRecorder;
/// 当前目标平台默认原生命令缓冲类型（Windows 为 `zenui-dx12::Dx12CommandBuffer`）。
#[cfg(windows)]
pub type PlatformCommandBuffer = zenui_dx12::Dx12CommandBuffer;

/// 当前目标平台默认 GPU 后端类型（非 Windows 过渡期为 `WgpuBackend`）。
#[cfg(not(windows))]
pub type PlatformBackend = WgpuBackend;
/// 当前目标平台默认 GPU 设备类型（非 Windows 过渡期为 `WgpuDevice`）。
#[cfg(not(windows))]
pub type PlatformDevice = WgpuDevice;
/// 当前目标平台默认命令录制器类型（非 Windows 过渡期为 `WgpuCommandRecorder`）。
#[cfg(not(windows))]
pub type PlatformCommandRecorder = WgpuCommandRecorder;
/// 当前目标平台默认命令缓冲类型（非 Windows 过渡期为 `WgpuCommandBuffer`）。
#[cfg(not(windows))]
pub type PlatformCommandBuffer = WgpuCommandBuffer;

#[cfg(not(windows))]
pub use wgpu_backend::{
    WgpuBackend, WgpuDevice, WgpuSurface, WgpuSurfaceFrame, adapter_info_from_wgpu,
};
#[cfg(not(windows))]
pub use wgpu_conv::acquire_status_from_wgpu;
#[cfg(not(windows))]
pub use wgpu_recorder::{WgpuCommandBuffer, WgpuCommandRecorder};

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use zenui_gpu::{
    BindGroupId, ClearColor, CommandRecorder, ExternalTextureDesc, ExternalTextureHandle, GpuError,
    RectU32, RenderDevice, SurfaceLease, TargetOpacityClass, TextureFormat as GpuTextureFormat,
    TextureId, TextureViewId,
};
pub use zenui_style::theme::HighContrastColors;

use crate::paint::PaintFrame;
use crate::paint::{PaintCache, PaintStats};
use crate::scene::Scene;

type PreparedSdfGpuResources = (
    HashMap<u64, BindGroupId>,
    Option<(TextureViewId, BindGroupId, (u32, u32))>,
);

/// 进程内的设备代际计数器；每个 [`GpuRenderer`] 实例拿到唯一代际。
static NEXT_DEVICE_EPOCH: AtomicU64 = AtomicU64::new(1);

/// 持有原生 Tier-0 SDF、Tier-1 内联 `SparseStrips`、嵌套 `R8Unorm` 裁剪图集、任意深度隔离混合层引擎与
/// 单提交 Render-Graph v3 滤镜/蒙版/背景滤镜管线的渲染器；每次渲染完整重放 [`Scene`]。
pub struct GpuRenderer {
    config: RenderTargetConfig,
    backend: PlatformDevice,
    /// 本实例的设备代际；纹理缓存条目必须与它相同才可复用。
    epoch: u64,
    /// 常驻 2D 图像缓存（声明在 `sdf_atlas` 与 `sdf_pipelines` 之前，确保图像绑定组先于共享采样器与父布局销毁）。
    images: sdf_image::ImageTextureCache,
    /// 按需初始化的原生 Tier-1 `SparseStrips`、嵌套 `R8Unorm` 裁剪栈与任意深度隔离/混合/模糊层引擎
    /// （声明在 `filter_pipelines`、`sdf_atlas` 与 `sdf_pipelines` 之前，确保外部滤镜视图绑定组、
    /// 子管线与子绑定组均先于父视图、共享采样器与父布局销毁）。
    native_vector: Option<native_vector_engine::NativeVectorEngine>,
    /// 按需初始化的统一 WGSL 效果/滤镜后处理管线与离屏纹理池（无滤镜帧保持 `None`）。
    #[cfg(feature = "effects")]
    filter_pipelines: Option<filter_pipeline::FilterPipelines>,
    /// 按需初始化的双轨宽色域/HDR/EDR/PQ 输出 Pass 管线池。
    output_pass: Option<output_pass::OutputPassPipeline>,
    /// 按需初始化的现代光学材质引擎（连续 Dual Kawase / Progressive Blur / Liquid Glass / Acrylic / Mica）。
    #[cfg(feature = "optical-material")]
    optical_material: Option<optical_material::OpticalMaterialEngine>,
    /// 按需初始化的零拷贝外部表面注册表（声明在 `sdf_pipelines` 之前，先于父 `atlas_bgl` 销毁）。
    external_surfaces: Option<external_surface::ExternalSurfaceRegistry>,
    /// 按需初始化的条件根级深度预通与 Pass 2 Early-Z 管线（声明在 `sdf_pipelines` 之前，先于父布局销毁）。
    early_z: Option<early_z::EarlyZPipeline>,
    /// 条件 Early-Z 策略与最近一帧观测统计。
    early_z_policy: early_z::EarlyZPolicy,
    last_early_z_stats: early_z::EarlyZStats,
    /// 自适应滚动瓦片环与 `Tier-1S` 非自别名搬移暂存纹理。
    scroll_tile_ring: crate::scene::ScrollTileRing,
    scroll_blit_scratch: Option<scroll_blit::OwnedScrollScratch>,
    scroll_frame_seq: u64,
    /// 多页格式分离图集、`Slug` 曲线分带缓存与隔离不透明度离屏池（均声明在 `sdf_pipelines` 之前，
    /// 确保析构时子 `BindGroupId` 严格先于父 `BindSlotLayoutId` 销毁）。
    sdf_atlas: sdf_atlas::SdfMaskAtlas,
    slug_cache: slug_text::SlugGlyphCache,
    sdf_opacity: sdf_opacity::SdfOpacityScratch,
    /// 原生 GPU 实例化 SDF 管线与复用规划缓冲。
    sdf_pipelines: Option<sdf_pipeline::SdfPipelines>,
    sdf_batches: sdf_pipeline::SdfBatchBuffers,
    sdf_scratch: sdf_planner::SdfPlannerScratch,
    /// 最近一帧通过原生 SDF 与 Tier-1 `SparseStrips` 管线发出的实例与统计计数。
    last_sdf_stats: (u32, u32),
    last_sdf_sprites: u32,
    last_sdf_images: u32,
    last_sdf_slugs: u32,
    last_sdf_draw_runs: u32,
    last_cmdc_culled: u32,
    last_shadow_ring_skipped: u32,
    last_sparse_strips: u32,
    last_isolation_layers: u32,
    last_clip_mask_slots: u32,
}

impl GpuRenderer {
    /// 为目标配置创建渲染器；视图必须与该配置的格式和尺寸一致。
    pub fn new(context: &GpuContext, config: RenderTargetConfig) -> Self {
        Self::from_backend_device(context.backend_device().clone(), config)
    }

    /// 用已有的后端无关 [`PlatformDevice`] 创建渲染器。
    pub fn from_backend_device(backend: PlatformDevice, config: RenderTargetConfig) -> Self {
        let epoch = NEXT_DEVICE_EPOCH.fetch_add(1, Ordering::Relaxed);
        Self {
            config,
            backend,
            epoch,
            images: sdf_image::ImageTextureCache::new(epoch),
            native_vector: None,
            #[cfg(feature = "effects")]
            filter_pipelines: None,
            output_pass: None,
            #[cfg(feature = "optical-material")]
            optical_material: None,
            external_surfaces: None,
            early_z: None,
            early_z_policy: early_z::EarlyZPolicy::Auto,
            last_early_z_stats: early_z::EarlyZStats::default(),
            scroll_tile_ring: crate::scene::ScrollTileRing::default(),
            scroll_blit_scratch: None,
            scroll_frame_seq: 0,
            sdf_pipelines: None,
            sdf_atlas: sdf_atlas::SdfMaskAtlas::new(),
            slug_cache: slug_text::SlugGlyphCache::new(),
            sdf_opacity: sdf_opacity::SdfOpacityScratch::new(),
            sdf_batches: sdf_pipeline::SdfBatchBuffers::default(),
            sdf_scratch: sdf_planner::SdfPlannerScratch::default(),
            last_sdf_stats: (0, 0),
            last_sdf_sprites: 0,
            last_sdf_images: 0,
            last_sdf_slugs: 0,
            last_sdf_draw_runs: 0,
            last_cmdc_culled: 0,
            last_shadow_ring_skipped: 0,
            last_sparse_strips: 0,
            last_isolation_layers: 0,
            last_clip_mask_slots: 0,
        }
    }

    /// 获取本渲染器绑定的 [`PlatformDevice`]（实现 [`zenui_gpu::RenderDevice`]）。
    pub const fn backend_device(&self) -> &PlatformDevice {
        &self.backend
    }

    /// 调整目标尺寸或格式；格式不变时复用已有的渲染管线与离屏纹理池，
    /// 仅在格式变更时释放受格式影响的管线对象（惰性等待下次实际需要再重建）。
    pub fn resize(&mut self, config: RenderTargetConfig) {
        self.images.clear_ephemeral_mip_resources();
        if let Some(nv) = self.native_vector.as_mut() {
            // 任何格式或尺寸变更前先释放引用外部滤镜视图的临时绑定组。
            nv.clear_frame_ephemeral_bgs();
        }
        if self.config.format != config.format {
            self.sdf_opacity.clear_for_format_change();
        }
        let next_gpu_fmt = config.gpu_format();
        if let Some(nv) = self.native_vector.as_ref()
            && nv.format() != next_gpu_fmt
        {
            self.native_vector = None;
        }
        #[cfg(feature = "effects")]
        if let Some(pipes) = self.filter_pipelines.as_mut()
            && pipes.format() != next_gpu_fmt
        {
            self.filter_pipelines = None;
        }
        if let Some(op) = self.output_pass.as_mut() {
            op.clear_ephemeral_bgs();
        }
        #[cfg(feature = "optical-material")]
        if let Some(om) = self.optical_material.as_mut() {
            om.clear_ephemeral_bgs();
            if om.format() != next_gpu_fmt {
                self.optical_material = None;
            }
        }
        if let Some(ext) = self.external_surfaces.as_mut() {
            ext.clear_ephemeral_bgs();
            ext.set_format(next_gpu_fmt);
        }
        if let Some(ez) = self.early_z.as_mut() {
            ez.clear_ephemeral_bgs();
            if ez.format() != next_gpu_fmt {
                self.early_z = None;
            }
        }
        if self.config.format != config.format {
            self.scroll_blit_scratch = None;
        }
        self.scroll_tile_ring.invalidate(None);
        if let Some(sdf) = self.sdf_pipelines.as_mut()
            && sdf.format() != next_gpu_fmt
        {
            // 先释放引用旧 `vp_bgl` / `atlas_bgl` / `slug_bgl` / `layer_bgl` 的子管线与绑定组，再销毁 `SdfPipelines`。
            // `external_surfaces` 持有独立 `vp_bgl`/`tex_bgl`，已在上方通过 `set_format` 保留活跃租约。
            self.native_vector = None;
            self.early_z = None;
            self.images.clear_bind_groups(&self.backend);
            self.sdf_atlas.clear_gpu_for_layout_change();
            self.slug_cache.clear_gpu_for_layout_change();
            self.sdf_opacity.clear_for_format_change();
            self.sdf_pipelines = None;
        }
        self.reset_last_sdf_stats();
        self.config = config;
    }

    fn reset_last_sdf_stats(&mut self) {
        self.last_sdf_stats = (0, 0);
        self.last_sdf_sprites = 0;
        self.last_sdf_images = 0;
        self.last_sdf_slugs = 0;
        self.last_sdf_draw_runs = 0;
        self.last_cmdc_culled = 0;
        self.last_shadow_ring_skipped = 0;
        self.last_sparse_strips = 0;
        self.last_isolation_layers = 0;
        self.last_clip_mask_slots = 0;
        self.last_early_z_stats = early_z::EarlyZStats::default();
    }

    /// 返回最近一帧原生 GPU SDF 管线发出的 `(quads, shadows)` 实例数（诊断与回归验证用）。
    pub const fn last_sdf_instance_counts(&self) -> (u32, u32) {
        self.last_sdf_stats
    }

    /// 返回最近一帧原生 GPU SDF 多页精灵管线发出的字形/图标实例数（诊断与回归验证用）。
    pub const fn last_sdf_sprite_count(&self) -> u32 {
        self.last_sdf_sprites
    }

    /// 返回最近一帧原生 GPU `sdf_image` 管线发出的 2D 图像实例数（诊断与回归验证用）。
    pub const fn last_sdf_image_count(&self) -> u32 {
        self.last_sdf_images
    }

    /// 返回最近一帧原生 GPU 公有领域 `Slug` 二次贝塞尔文本管线发出的字形实例数（诊断与回归验证用）。
    pub const fn last_sdf_slug_count(&self) -> u32 {
        self.last_sdf_slugs
    }

    /// 返回 `Slug` 曲线分带缓存统计 `(cached_glyphs, cached_curves, budget_throttles_total)`（诊断与回归验证用）。
    pub fn slug_cache_stats(&self) -> (usize, usize, u64) {
        self.slug_cache.stats()
    }

    /// 返回三类格式分离图集当前页数 `(mask_r8, lcd_rgba8, color_rgba8)`（诊断与回归验证用）。
    pub fn atlas_page_counts(&self) -> (usize, usize, usize) {
        self.sdf_atlas.page_counts()
    }

    /// 返回三类格式分离图集累计 LRU 驱逐次数 `(mask_r8, lcd_rgba8, color_rgba8)`（诊断与回归验证用）。
    pub fn atlas_eviction_counts(&self) -> (u64, u64, u64) {
        self.sdf_atlas.eviction_counts()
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

    /// 返回最近一帧原生 Tier-1 内联 `SparseStrips` 发出的 24 字节稀疏条带总数（诊断与回归验证用）。
    pub const fn last_sparse_strip_count(&self) -> u32 {
        self.last_sparse_strips
    }

    /// 返回最近一帧原生隔离图层栈执行的离屏图层数（诊断与回归验证用）。
    pub const fn last_isolation_layer_count(&self) -> u32 {
        self.last_isolation_layers
    }

    /// 返回最近一帧嵌套 `R8Unorm` 裁剪掩码图集分配的槽位数（诊断与回归验证用）。
    pub const fn last_clip_mask_slot_count(&self) -> u32 {
        self.last_clip_mask_slots
    }

    /// 释放输出 Pass、光学材质、外部表面、图像 Mipmap 与 Early-Z 管线在上一帧退役的临时绑定组与缓冲（提交完成或帧切换时调用）。
    pub fn clear_post_ephemeral_bgs(&mut self) {
        self.images.commit_submitted_uploads();
        if let Some(op) = self.output_pass.as_mut() {
            op.clear_ephemeral_bgs();
        }
        #[cfg(feature = "optical-material")]
        if let Some(om) = self.optical_material.as_mut() {
            om.clear_ephemeral_bgs();
        }
        if let Some(ext) = self.external_surfaces.as_mut() {
            ext.clear_ephemeral_bgs();
        }
        if let Some(ez) = self.early_z.as_mut() {
            ez.clear_ephemeral_bgs();
        }
    }

    /// 录制或提交失败时撤销本帧未提交的新上传图像纹理并清理所有瞬态绑定组，避免未执行 Mipmap 的纹理滞留缓存。
    pub fn rollback_unsubmitted_frame(&mut self) {
        self.images.rollback_unsubmitted_uploads();
        if let Some(op) = self.output_pass.as_mut() {
            op.clear_ephemeral_bgs();
        }
        #[cfg(feature = "optical-material")]
        if let Some(om) = self.optical_material.as_mut() {
            om.clear_ephemeral_bgs();
        }
        if let Some(ext) = self.external_surfaces.as_mut() {
            ext.clear_ephemeral_bgs();
        }
        if let Some(ez) = self.early_z.as_mut() {
            ez.clear_ephemeral_bgs();
        }
    }

    /// 配置条件根级纯深度 Early-Z 策略（默认 [`EarlyZPolicy::Auto`]）。
    pub fn set_early_z_policy(&mut self, policy: early_z::EarlyZPolicy) {
        self.early_z_policy = policy;
    }

    /// 读取当前条件 Early-Z 策略。
    pub const fn early_z_policy(&self) -> early_z::EarlyZPolicy {
        self.early_z_policy
    }

    /// 返回最近一帧条件 Early-Z 的决策与执行观测统计。
    pub const fn last_early_z_stats(&self) -> early_z::EarlyZStats {
        self.last_early_z_stats
    }

    /// 返回自适应滚动瓦片环的观测统计。
    pub const fn scroll_tile_ring_stats(&self) -> crate::scene::ScrollTileRingStats {
        self.scroll_tile_ring.stats()
    }

    /// 在当前渲染器设备上登记外部 GPU 纹理视图（`<canvas>` / 3D / 硬件视频）并返回 [`SurfaceLease`]。
    pub fn register_external_surface_lease(
        &mut self,
        view_id: TextureViewId,
        desc: ExternalTextureDesc,
        owner_generation: u64,
        committed_serial: u64,
    ) -> Result<SurfaceLease, GpuError> {
        let gpu_fmt = self.config.gpu_format();
        let reg = self.external_surfaces.get_or_insert_with(|| {
            external_surface::ExternalSurfaceRegistry::new(&self.backend, gpu_fmt)
        });
        reg.register_lease(view_id, desc, owner_generation, committed_serial)
    }

    /// 注销已登记的外部表面租约，立即释放其设备外部句柄与绑定组。
    pub fn unregister_external_surface_lease(&mut self, handle: ExternalTextureHandle) {
        if let Some(reg) = self.external_surfaces.as_mut() {
            reg.unregister_lease(handle);
        }
    }

    /// 在给定 [`CommandRecorder`] 内零拷贝绘制一张已登记外部表面租约（严格校验纪元、LUID、围栏与非自别名）。
    pub fn encode_external_surface<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        draw: &external_surface::ExternalSurfaceDraw,
    ) -> Result<(), RenderError> {
        let samplers = self.sdf_atlas.ensure_shared_samplers(&self.backend);
        let Some(reg) = self.external_surfaces.as_mut() else {
            return Err(RenderError::Render {
                message: String::from("external surface handle not registered in renderer"),
            });
        };
        reg.encode(recorder, dst_view, dst_size, samplers, draw)
    }

    /// 录制双轨宽色域/HDR/EDR/PQ 输出 Pass，将扩展线性 `Rgba16Float` 持久目标转换写入交换链后备缓冲。
    ///
    /// - `regions` 为空时执行全帧写入；非空时使用 `LoadOp::Load` + 逐块剪裁矩形，严格保全 `R_cur` 以外原像素。
    /// - 命令队列提交后须调用 [`Self::clear_post_ephemeral_bgs`] 复位帧内单调 Uniform 游标并释放瞬态绑定组。
    #[allow(clippy::too_many_arguments)]
    pub fn encode_output_pass<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        src_view: TextureViewId,
        dst_view: TextureViewId,
        dst_format: GpuTextureFormat,
        dst_width: u32,
        dst_height: u32,
        params: output_pass::OutputPassParams,
        regions: &[RectU32],
        is_opaque: bool,
    ) {
        let pipe = self
            .output_pass
            .get_or_insert_with(|| output_pass::OutputPassPipeline::new(&self.backend));
        pipe.encode(
            recorder, src_view, dst_view, dst_format, dst_width, dst_height, params, regions,
            is_opaque,
        );
    }

    /// 在同一 [`CommandRecorder`] 内录制现代光学材质（连续 Dual Kawase / Progressive Blur /
    /// Liquid Glass / Acrylic / Mica），从只读 `backdrop_view` 的合法槽位 `backdrop_rect` 合成至 `dst_view`。
    ///
    /// 命令队列提交后须调用 [`Self::clear_post_ephemeral_bgs`] 复位帧内单调 Uniform 游标并释放瞬态资源。
    #[cfg(feature = "optical-material")]
    #[allow(clippy::too_many_arguments)]
    pub fn encode_optical_material<R: CommandRecorder>(
        &mut self,
        recorder: &mut R,
        backdrop_view: TextureViewId,
        backdrop_size: (u32, u32),
        backdrop_rect: RectU32,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        dst_rect: RectU32,
        spec: optical_material::OpticalMaterialSpec,
    ) {
        let fmt = self.config.gpu_format();
        let need_new = self
            .optical_material
            .as_ref()
            .is_none_or(|engine| engine.format() != fmt);
        if need_new {
            self.optical_material = Some(optical_material::OpticalMaterialEngine::new(
                &self.backend,
                fmt,
            ));
        }
        self.optical_material
            .as_mut()
            .expect("optical engine initialized")
            .encode(
                recorder,
                backdrop_view,
                backdrop_size,
                backdrop_rect,
                dst_view,
                dst_size,
                dst_rect,
                spec,
            );
    }

    /// 校验并将外部 [`SurfaceLease`]（视频帧、WebView 或 D3D11/DX12 共享纹理）经原生 `sdf_image`
    /// 管线合成至目标视图；租约失效、纪元不匹配或裁剪越界时返回 [`RenderError`]。
    #[allow(clippy::too_many_arguments)]
    pub fn composite_external_surface_lease(
        &mut self,
        lease: &SurfaceLease,
        dst_rect: [f32; 4],
        radii: [f32; 4],
        opacity: f32,
        use_linear: bool,
        target_view: TextureViewId,
        clear_color: Option<ClearColor>,
    ) -> Result<(), RenderError> {
        let (target_fmt, target_w, target_h) = self
            .backend
            .texture_view_info(target_view)
            .ok_or_else(|| RenderError::Render {
                message: format!("unknown target texture view id {}", target_view.raw()),
            })?;
        let expected_fmt = self.config.gpu_format();
        if target_fmt != expected_fmt {
            return Err(RenderError::Render {
                message: format!(
                    "target texture format {:?} does not match renderer config format {:?}",
                    target_fmt, expected_fmt
                ),
            });
        }
        let target_size = (target_w, target_h);
        let gpu_fmt = expected_fmt;
        let (vp_bg, image_bgl, img_pipe) = {
            let sdf = self
                .sdf_pipelines
                .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
            sdf.upload_viewport_for_external_surface(target_size);
            (
                sdf.viewport_bg(),
                sdf.image_bgl(),
                sdf.ensure_image_pipeline(),
            )
        };
        let samplers = self.sdf_atlas.ensure_shared_samplers(&self.backend);
        let mut rec = self
            .backend
            .create_command_recorder(Some("zenui external lease composite"));
        let (ext_bg, inst_buf) = sdf_image::encode_external_surface_lease_draw(
            &self.backend,
            vp_bg,
            image_bgl,
            samplers,
            img_pipe,
            lease,
            dst_rect,
            radii,
            opacity,
            use_linear,
            target_view,
            target_size,
            clear_color,
            &mut rec,
        )?;
        let cmd = self.backend.finish_recorder(rec);
        let res = self.backend.submit(cmd).map_err(|e| RenderError::Render {
            message: e.to_string(),
        });
        self.backend.destroy_bind_group(ext_bg);
        self.backend.destroy_buffer(inst_buf);
        res
    }

    fn prepare_sdf_gpu_resources(
        &mut self,
        gpu_fmt: GpuTextureFormat,
        opacity_req: Option<(u32, u32)>,
        target_tex_size: (u32, u32),
        clear_rgba: [u8; 4],
        need_scissor_clear: bool,
    ) -> PreparedSdfGpuResources {
        let (atlas_bgl, image_bgl, slug_bgl, layer_bgl) = {
            let sdf = self
                .sdf_pipelines
                .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
            (
                sdf.atlas_bgl(),
                sdf.image_bgl(),
                sdf.slug_bgl(),
                sdf.layer_bgl(),
            )
        };
        if self.sdf_batches.total_sprites() > 0 {
            self.sdf_atlas.flush_to_gpu(&self.backend, atlas_bgl);
        }
        if self.sdf_batches.total_slugs() > 0 {
            self.slug_cache.flush_to_gpu(&self.backend, slug_bgl);
        }
        let image_bgs = if self.sdf_batches.total_images() > 0 {
            let samplers = self.sdf_atlas.ensure_shared_samplers(&self.backend);
            self.images
                .prepare_bind_groups(&self.backend, image_bgl, samplers)
        } else {
            HashMap::new()
        };
        let opacity_gpu = if self.sdf_batches.has_opacity()
            && let Some(req_size) = opacity_req
        {
            self.sdf_opacity
                .ensure_gpu(&self.backend, gpu_fmt, layer_bgl, req_size)
        } else {
            self.sdf_opacity.note_idle_frame();
            None
        };
        let opacity_size = opacity_gpu.map(|(_, _, sz)| sz);
        self.sdf_pipelines
            .as_mut()
            .expect("sdf initialized")
            .upload_frame(
                target_tex_size,
                clear_rgba,
                opacity_size,
                need_scissor_clear,
                &self.sdf_batches,
            );
        (image_bgs, opacity_gpu)
    }

    /// 判定当前目标是否可启用水平子像素 LCD 双源混合文本，并返回 `Some(is_bgr)`。
    fn resolve_lcd_is_bgr(
        &mut self,
        gpu_fmt: GpuTextureFormat,
        opacity_class: TargetOpacityClass,
        opaque_bg: bool,
    ) -> Option<bool> {
        if !opaque_bg {
            return None;
        }
        let is_bgr = sdf_image::subpixel_lcd_is_bgr(
            opacity_class,
            self.backend.capabilities().dual_source_blending,
            self.config.subpixel_layout(),
        )?;
        let sdf = self
            .sdf_pipelines
            .get_or_insert_with(|| sdf_pipeline::SdfPipelines::new(&self.backend, gpu_fmt));
        sdf.probe_lcd_text_pipeline().then_some(is_bgr)
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_hybrid_target<R: CommandRecorder>(
        &mut self,
        frame: &PaintFrame,
        scale: f32,
        palette: RenderPalette,
        device_max: u32,
        max_filter_dims: (u32, u32),
        resolved_filters: &HashMap<u32, crate::paint::ResolvedFilterSlot>,
        partial: Option<&crate::paint::PartialEncodePlan>,
        target_texture: Option<TextureId>,
        target_view_id: TextureViewId,
        target_tex_size: (u32, u32),
        opacity_class: TargetOpacityClass,
        clear_rects: Option<&[[u32; 4]]>,
        tier1s_blit: Option<&crate::scene::ScrollBlitOp>,
        recorder: &mut R,
        glyph_fallbacks: &mut u64,
        tile_budget: &mut usize,
    ) -> Result<(u64, bool, bool), RenderError> {
        let empty_backdrops = HashMap::new();
        let gpu_fmt = self.config.gpu_format();
        let is_partial_main = clear_rects.is_some() && resolved_filters.is_empty();
        let lcd_is_bgr =
            self.resolve_lcd_is_bgr(gpu_fmt, opacity_class, palette.background[3] == 255);
        let hybrid = sdf_planner::plan_hybrid_frame(
            frame,
            scale,
            palette,
            (self.config.width, self.config.height),
            device_max,
            gpu_fmt,
            lcd_is_bgr,
            resolved_filters,
            partial,
            is_partial_main,
            &mut self.sdf_atlas,
            &mut self.slug_cache,
            &mut self.sdf_opacity,
            &mut self.sdf_scratch,
            &mut self.sdf_batches,
        );

        // `Tier-1S` 仅在整帧全部展示项严格停留在纯 Tier-0 SDF（零 `VelloOnly`/零字形回退）时
        // 方可执行搬移与局部裁剪重绘；否则零拷贝立即中止，由调用方无损回退至增量/全帧渲染。
        if tier1s_blit.is_some()
            && !hybrid.is_some_and(|p| p.full_frame_pure_sdf && !p.any_vello_work)
        {
            return Ok((0, false, false));
        }

        let use_sdf_path = hybrid.is_some_and(|p| {
            !p.any_vello_work || self.sdf_batches.has_pre() || self.sdf_batches.has_post()
        });
        let Some(plan) = hybrid.filter(|_| use_sdf_path) else {
            self.reset_last_sdf_stats();
            self.sdf_opacity.note_idle_frame();
            if let Some(ez) = self.early_z.as_mut() {
                ez.note_idle_frame();
            }
            let ops = self.render_native_vector_full(
                frame,
                scale,
                palette,
                device_max,
                max_filter_dims,
                resolved_filters,
                &empty_backdrops,
                partial,
                target_texture,
                target_view_id,
                target_tex_size,
                opacity_class,
                clear_rects,
                recorder,
                glyph_fallbacks,
                tile_budget,
            )?;
            return Ok((ops, false, false));
        };

        self.last_sdf_stats = (
            self.sdf_batches.total_quads(),
            self.sdf_batches.total_shadows(),
        );
        self.last_sdf_sprites = self.sdf_batches.total_sprites();
        self.last_sdf_images = self.sdf_batches.total_images();
        self.last_sdf_slugs = self.sdf_batches.total_slugs();
        self.last_sdf_draw_runs = self.sdf_batches.draw_run_count();
        self.last_cmdc_culled = plan.culling_stats.cmdc_culled_draws;
        self.last_shadow_ring_skipped = plan.culling_stats.shadow_ring_skipped;
        self.last_sparse_strips = 0;
        self.last_isolation_layers = 0;
        self.last_clip_mask_slots = 0;
        if plan.any_vello_work {
            self.last_early_z_stats = early_z::EarlyZStats::default();
            if let Some(ez) = self.early_z.as_mut() {
                ez.note_idle_frame();
            }
            let ops = self.execute_native_hybrid_frame(
                frame,
                scale,
                palette,
                device_max,
                max_filter_dims,
                resolved_filters,
                &empty_backdrops,
                partial,
                &plan,
                target_texture,
                target_view_id,
                target_tex_size,
                opacity_class,
                clear_rects,
                recorder,
                glyph_fallbacks,
                tile_budget,
            )?;
            return Ok((ops, false, false));
        }
        *glyph_fallbacks += plan.pure_sdf_glyph_fallbacks;

        let need_scissor_clear = clear_rects.is_some();
        let (image_bgs, opacity_gpu) = self.prepare_sdf_gpu_resources(
            gpu_fmt,
            plan.opacity_tex_size,
            target_tex_size,
            palette.background,
            need_scissor_clear,
        );
        let layer_bg = opacity_gpu.map(|(_, bg, _)| bg);
        let slug_bg = self.slug_cache.bind_group();
        let bg_clear = sdf_pipeline::premul_clear_color_for_format(palette.background, gpu_fmt);
        let has_pre = self.sdf_batches.has_pre();
        let has_post = self.sdf_batches.has_post();
        let pre_handles_clear = has_pre || !has_post;

        // 条件根级纯深度整数内切核 Early-Z：仅限全帧、无局部裁剪、零离屏滤镜且纯 `pre_runs` 的 Tier-0 帧。
        let early_z_plan = if clear_rects.is_none() && resolved_filters.is_empty() && !has_post {
            early_z::plan_early_z_for_batches(
                self.early_z_policy,
                &self.sdf_batches,
                (u32::from(self.config.width), u32::from(self.config.height)),
            )
        } else {
            None
        };

        if let Some(ez_plan) = early_z_plan {
            let sdf = self.sdf_pipelines.as_mut().expect("sdf initialized");
            let ez = self
                .early_z
                .get_or_insert_with(|| early_z::EarlyZPipeline::new(&self.backend, gpu_fmt));
            if ez.prepare_pass2_pipelines(sdf, &ez_plan) {
                if let Some((op_view, _, _)) = opacity_gpu {
                    sdf.encode_opacity_pass(
                        recorder,
                        op_view,
                        &self.sdf_batches.opacity_runs,
                        &self.sdf_atlas,
                        &image_bgs,
                        slug_bg,
                    );
                }
                ez.encode(
                    recorder,
                    sdf,
                    &ez_plan,
                    target_view_id,
                    target_tex_size,
                    opacity_class,
                    palette.background,
                    bg_clear,
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                    layer_bg,
                );
                self.last_early_z_stats = ez_plan.stats;
                return Ok((plan.pure_sdf_ops_count, plan.full_frame_pure_sdf, false));
            }
        }

        self.last_early_z_stats = early_z::EarlyZStats::default();
        if let Some(ez) = self.early_z.as_mut() {
            ez.note_idle_frame();
        }

        // 纯 Tier-0 SDF 路径：离屏隔离不透明度预渲染 + 全帧或零 `scratch` 裁剪重放。
        {
            let sdf = self.sdf_pipelines.as_ref().expect("sdf initialized");
            if let Some((op_view, _, _)) = opacity_gpu {
                sdf.encode_opacity_pass(
                    recorder,
                    op_view,
                    &self.sdf_batches.opacity_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                );
            }
            if let Some(op) = tier1s_blit {
                scroll_blit::record_tier1s_scroll_copy(
                    recorder,
                    &self.backend,
                    &mut self.scroll_blit_scratch,
                    target_texture.expect("persistent texture ready"),
                    gpu_fmt,
                    op,
                );
            }
            if let Some(rects) = clear_rects {
                sdf.encode_runs_scissored(
                    recorder,
                    target_view_id,
                    opacity_class,
                    rects,
                    &self.sdf_batches.pre_runs,
                    &self.sdf_batches.post_runs,
                    &self.sdf_atlas,
                    &image_bgs,
                    slug_bg,
                    layer_bg,
                );
            } else {
                if pre_handles_clear {
                    sdf.encode_runs(
                        recorder,
                        target_view_id,
                        opacity_class,
                        Some(bg_clear),
                        &self.sdf_batches.pre_runs,
                        &self.sdf_atlas,
                        &image_bgs,
                        slug_bg,
                        layer_bg,
                    );
                }
                if has_post {
                    let post_clear = (!pre_handles_clear).then_some(bg_clear);
                    sdf.encode_runs(
                        recorder,
                        target_view_id,
                        opacity_class,
                        post_clear,
                        &self.sdf_batches.post_runs,
                        &self.sdf_atlas,
                        &image_bgs,
                        slug_bg,
                        layer_bg,
                    );
                }
            }
        }

        Ok((
            plan.pure_sdf_ops_count,
            plan.full_frame_pure_sdf,
            tier1s_blit.is_some(),
        ))
    }

    /// 经后端无关 [`TextureViewId`] 与 [`PlatformCommandRecorder`] 编码完整帧；调用方负责 `finish_recorder` 与 `submit`，
    /// 并在提交成功后调用 [`Self::clear_post_ephemeral_bgs`]、录制或提交失败时调用 [`Self::rollback_unsubmitted_frame`]。
    pub fn render_with_recorder(
        &mut self,
        scene: &Scene,
        target: TextureViewId,
        recorder: &mut PlatformCommandRecorder,
    ) -> Result<(), RenderError> {
        let mut paint = PaintCache::new();
        self.render_prepared_with_recorder(scene, &mut paint, target, recorder)
            .map(|_| ())
    }

    /// 经后端无关 [`TextureViewId`] 直接创建命令录制器、编码完整帧并提交至当前设备队列。
    pub fn render_to_view(
        &mut self,
        scene: &Scene,
        target: TextureViewId,
    ) -> Result<(), RenderError> {
        let mut paint = PaintCache::new();
        self.render_prepared_to_view(scene, &mut paint, target)
            .map(|_| ())
    }

    /// 经后端无关 [`TextureViewId`] 用保留绘制记录编码完整帧并立即提交至当前设备队列。
    pub fn render_prepared_to_view(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        target: TextureViewId,
    ) -> Result<PaintStats, RenderError> {
        let mut rec = self.backend.create_command_recorder(Some("zenui render"));
        let stats = match self.render_prepared_with_recorder(scene, paint, target, &mut rec) {
            Ok(stats) => stats,
            Err(err) => {
                self.rollback_unsubmitted_frame();
                return Err(err);
            }
        };
        let cmd = self.backend.finish_recorder(rec);
        match self.backend.submit(cmd) {
            Ok(()) => {
                self.clear_post_ephemeral_bgs();
                Ok(stats)
            }
            Err(error) => {
                self.rollback_unsubmitted_frame();
                Err(RenderError::Render {
                    message: error.to_string(),
                })
            }
        }
    }

    /// 经后端无关 [`TextureViewId`] 与 [`PlatformCommandRecorder`] 用保留绘制记录编码完整帧；
    /// 提交成功后调用 [`Self::clear_post_ephemeral_bgs`]，录制或提交失败时调用 [`Self::rollback_unsubmitted_frame`]。
    pub fn render_prepared_with_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        target: TextureViewId,
        recorder: &mut PlatformCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_with_omissions_recorder(scene, paint, &[], target, recorder)
    }

    /// 经后端无关 [`TextureViewId`] 与 [`PlatformCommandRecorder`] 编码完整帧，跳过 `omitted_items`。
    pub fn render_prepared_with_omissions_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        target: TextureViewId,
        recorder: &mut PlatformCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_with_omissions_inner(scene, paint, omitted_items, target, recorder)
    }

    fn render_prepared_with_omissions_inner<R: CommandRecorder>(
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
        let (target_fmt, target_w, target_h) = self
            .backend
            .texture_view_info(target_view_id)
            .ok_or_else(|| RenderError::Render {
                message: format!("unknown target texture view id {}", target_view_id.raw()),
            })?;
        let expected_fmt = self.config.gpu_format();
        if target_fmt != expected_fmt {
            return Err(RenderError::Render {
                message: format!(
                    "target texture format {:?} does not match renderer config format {:?}",
                    target_fmt, expected_fmt
                ),
            });
        }
        let target_tex_size = (target_w, target_h);
        let palette = frame.palette;
        #[cfg(feature = "effects")]
        let gpu_fmt = self.config.gpu_format();
        self.sync_image_textures(frame, recorder)?;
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

        // 单帧仅推进一次图集帧号与 `Slug` 流控计数，并复位原生引擎单调槽位/退役资源，确保跨离屏分派与主通道同帧钉扎不驱逐。
        self.sdf_atlas.begin_frame();
        self.slug_cache.begin_frame();
        if let Some(nv) = self.native_vector.as_mut() {
            nv.begin_frame();
        }

        let mut glyph_fallbacks = 0_u64;
        let mut tile_budget = crate::paint::MAX_FRAME_BG_TILES;
        #[cfg(feature = "effects")]
        if filter_graph::frame_has_active_backdrops(frame) {
            self.reset_last_sdf_stats();
            self.sdf_opacity.note_idle_frame();
            if let Some(ez) = self.early_z.as_mut() {
                ez.note_idle_frame();
            }
            let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
            let native = self.native_vector.as_mut().expect("native vector ready");
            let encoded = backdrop_graph::render_frame_with_backdrops(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scene.viewport().scale(),
                frame,
                target_view_id,
                None,
                target_tex_size,
                TargetOpacityClass::OpaqueScanout,
                recorder,
                native,
                &mut self.sdf_atlas,
                &mut self.images,
                sprite_pipe,
                atlas_bgl,
                &mut self.filter_pipelines,
                &mut tile_budget,
            )?;
            stats.set_glyph_fallbacks(encoded.glyph_fallbacks);
            stats.set_ops_encoded(encoded.ops_encoded, false);
            return Ok(stats);
        }

        #[cfg(feature = "effects")]
        let resolved_filters = if filter_graph::frame_has_active_filters(frame) {
            let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
            let native = self.native_vector.as_mut().expect("native vector ready");
            filter_graph::execute_filter_graph(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scene.viewport().scale(),
                frame,
                None,
                recorder,
                native,
                &mut self.sdf_atlas,
                &mut self.images,
                sprite_pipe,
                atlas_bgl,
                &mut self.filter_pipelines,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?
        } else {
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            HashMap::new()
        };
        #[cfg(not(feature = "effects"))]
        let resolved_filters = HashMap::new();

        let (ops_encoded, _, _) = self.execute_hybrid_target(
            frame,
            scene.viewport().scale(),
            palette,
            device_max,
            (max_filter_w, max_filter_h),
            &resolved_filters,
            None,
            None,
            target_view_id,
            target_tex_size,
            TargetOpacityClass::OpaqueScanout,
            None,
            None,
            recorder,
            &mut glyph_fallbacks,
            &mut tile_budget,
        )?;
        stats.set_glyph_fallbacks(glyph_fallbacks);
        stats.set_ops_encoded(ops_encoded, false);
        Ok(stats)
    }

    /// 经后端无关 [`PlatformCommandRecorder`] 使用事务性持久目标 [`PersistentTarget`] 编码本帧。
    pub fn render_prepared_persistent_with_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        persistent: &mut PersistentTarget,
        recorder: &mut PlatformCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_persistent_with_omissions_recorder(
            scene,
            paint,
            &[],
            persistent,
            recorder,
        )
    }

    /// 经后端无关 [`PlatformCommandRecorder`] 使用事务性持久目标编码本帧，并跳过 `omitted_items`。
    pub fn render_prepared_persistent_with_omissions_recorder(
        &mut self,
        scene: &Scene,
        paint: &mut PaintCache,
        omitted_items: &[u32],
        persistent: &mut PersistentTarget,
        recorder: &mut PlatformCommandRecorder,
    ) -> Result<PaintStats, RenderError> {
        self.render_prepared_persistent_with_omissions_inner(
            scene,
            paint,
            omitted_items,
            persistent,
            recorder,
        )
    }

    fn render_prepared_persistent_with_omissions_inner<R: CommandRecorder>(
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
            self.config.subpixel_layout(),
        );
        let persistent_tex_size = persistent.alloc_size();
        let had_uncommitted_dirty = persistent.has_uncommitted_dirty();
        let effective_damage = persistent.effective_damage(stats.damage(), scene.viewport());
        // 在任何 GPU 编码或提交前先登记未提交脏区，确保中途出错或跳过提交时绝不丢脏。
        persistent.note_uncommitted(stats.damage(), scene.viewport());

        let can_try_partial = persistent.is_valid() && !stats.full_rebuild();
        if can_try_partial && effective_damage.is_empty() {
            if let Some(nv) = self.native_vector.as_mut() {
                nv.note_idle_frame();
            }
            #[cfg(feature = "effects")]
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            self.sdf_opacity.note_idle_frame();
            if let Some(ez) = self.early_z.as_mut() {
                ez.note_idle_frame();
            }
            self.reset_last_sdf_stats();
            persistent.set_last_encoded_rects(Vec::new());
            persistent.set_pending_frame_pure_sdf(persistent.last_frame_was_pure_sdf());
            stats.set_ops_encoded(0, true);
            return Ok(stats);
        }

        // `Tier-1S` 0-LSB 整数物理像素滚动解耦：须前帧持久目标与当前帧均严格停留在纯 Tier-0 SDF，
        // 满足全套门禁后经非自别名暂存纹理搬移存活像素，仅重绘新暴露边缘条带与滚动条轨道。
        #[cfg(feature = "effects")]
        let has_effects = filter_graph::frame_has_active_backdrops(frame)
            || filter_graph::frame_has_active_filters(frame);
        #[cfg(not(feature = "effects"))]
        let has_effects = false;
        let tier1s_plan = if can_try_partial
            && persistent.last_frame_was_pure_sdf()
            && !had_uncommitted_dirty
            && !has_effects
            && persistent.texture_id().is_some()
        {
            scroll_blit::try_plan_tier1s_scroll_blit(
                paint,
                frame,
                self.config.width,
                self.config.height,
                scale,
                gpu_fmt,
            )
        } else {
            None
        };

        self.sync_image_textures(frame, recorder)?;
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

        // 单帧严格推进一次图集帧号与 `Slug` 流控计数，并复位原生引擎单调槽位/退役资源。
        self.sdf_atlas.begin_frame();
        self.slug_cache.begin_frame();
        if let Some(nv) = self.native_vector.as_mut() {
            nv.begin_frame();
        }

        let mut glyph_fallbacks = 0_u64;
        let mut tile_budget = crate::paint::MAX_FRAME_BG_TILES;

        if let Some((op, plan)) = tier1s_plan {
            let p_tex = persistent.texture_id().expect("persistent texture ready");
            let clear_rects = scroll_blit::plan_clear_rects(&plan);
            let empty_filters = HashMap::new();
            let (ops_encoded, full_pure, blitted) = self.execute_hybrid_target(
                frame,
                scale,
                palette,
                device_max,
                (max_filter_w, max_filter_h),
                &empty_filters,
                Some(&plan),
                Some(p_tex),
                persistent_view_id,
                persistent_tex_size,
                TargetOpacityClass::OpaqueScanout,
                Some(&clear_rects),
                Some(&op),
                recorder,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?;
            if blitted {
                self.scroll_frame_seq = self.scroll_frame_seq.saturating_add(1);
                self.scroll_tile_ring
                    .record_blit(&op, self.scroll_frame_seq);
                persistent.set_last_encoded_rects(vec![op.present_damage_phys().into()]);
                persistent.set_pending_frame_pure_sdf(full_pure);
                stats.set_glyph_fallbacks(glyph_fallbacks);
                stats.set_ops_encoded(ops_encoded, true);
                stats.set_scroll_blitted(true);
                return Ok(stats);
            }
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

        if let Some(plan) = partial_plan {
            #[cfg(feature = "effects")]
            let resolved_filters = if !plan.active_filter_spans.is_empty() {
                let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
                let native = self.native_vector.as_mut().expect("native vector ready");
                filter_graph::execute_filter_graph(
                    &self.backend,
                    gpu_fmt,
                    (self.config.width, self.config.height),
                    (max_filter_w, max_filter_h),
                    scale,
                    frame,
                    Some(&plan.active_filter_spans),
                    recorder,
                    native,
                    &mut self.sdf_atlas,
                    &mut self.images,
                    sprite_pipe,
                    atlas_bgl,
                    &mut self.filter_pipelines,
                    &mut glyph_fallbacks,
                    &mut tile_budget,
                )?
            } else {
                if let Some(pipes) = self.filter_pipelines.as_mut() {
                    pipes.note_idle_frame();
                }
                HashMap::new()
            };
            #[cfg(not(feature = "effects"))]
            let resolved_filters = HashMap::new();

            let clear_rects = scroll_blit::plan_clear_rects(&plan);
            let encoded_phys_rects: Vec<RectU32> = clear_rects
                .iter()
                .map(|r| RectU32::new(r[0], r[1], r[2], r[3]))
                .collect();
            let (ops_encoded, full_pure, _) = self.execute_hybrid_target(
                frame,
                scale,
                palette,
                device_max,
                (max_filter_w, max_filter_h),
                &resolved_filters,
                Some(&plan),
                persistent.texture_id(),
                persistent_view_id,
                persistent_tex_size,
                TargetOpacityClass::OpaqueScanout,
                Some(&clear_rects),
                None,
                recorder,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?;
            persistent.set_last_encoded_rects(encoded_phys_rects);
            persistent.set_pending_frame_pure_sdf(
                resolved_filters.is_empty() && persistent.last_frame_was_pure_sdf() && full_pure,
            );
            stats.set_glyph_fallbacks(glyph_fallbacks);
            stats.set_ops_encoded(ops_encoded, true);
            return Ok(stats);
        }

        // 任一局部编码前置条件未满足：全帧重建写入持久目标。
        let full_phys_rect = vec![RectU32::new(
            0,
            0,
            u32::from(self.config.width),
            u32::from(self.config.height),
        )];
        #[cfg(feature = "effects")]
        if filter_graph::frame_has_active_backdrops(frame) {
            self.reset_last_sdf_stats();
            self.sdf_opacity.note_idle_frame();
            if let Some(ez) = self.early_z.as_mut() {
                ez.note_idle_frame();
            }
            let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
            let native = self.native_vector.as_mut().expect("native vector ready");
            let encoded = backdrop_graph::render_frame_with_backdrops(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scale,
                frame,
                persistent_view_id,
                persistent.texture_id(),
                persistent_tex_size,
                TargetOpacityClass::OpaqueScanout,
                recorder,
                native,
                &mut self.sdf_atlas,
                &mut self.images,
                sprite_pipe,
                atlas_bgl,
                &mut self.filter_pipelines,
                &mut tile_budget,
            )?;
            persistent.set_last_encoded_rects(full_phys_rect);
            persistent.set_pending_frame_pure_sdf(false);
            stats.set_glyph_fallbacks(encoded.glyph_fallbacks);
            stats.set_ops_encoded(encoded.ops_encoded, false);
            return Ok(stats);
        }

        #[cfg(feature = "effects")]
        let resolved_filters = if filter_graph::frame_has_active_filters(frame) {
            let (sprite_pipe, atlas_bgl) = self.ensure_native_vector_engine(gpu_fmt);
            let native = self.native_vector.as_mut().expect("native vector ready");
            filter_graph::execute_filter_graph(
                &self.backend,
                gpu_fmt,
                (self.config.width, self.config.height),
                (max_filter_w, max_filter_h),
                scale,
                frame,
                None,
                recorder,
                native,
                &mut self.sdf_atlas,
                &mut self.images,
                sprite_pipe,
                atlas_bgl,
                &mut self.filter_pipelines,
                &mut glyph_fallbacks,
                &mut tile_budget,
            )?
        } else {
            if let Some(pipes) = self.filter_pipelines.as_mut() {
                pipes.note_idle_frame();
            }
            HashMap::new()
        };
        #[cfg(not(feature = "effects"))]
        let resolved_filters = HashMap::new();

        let (ops_encoded, full_pure, _) = self.execute_hybrid_target(
            frame,
            scale,
            palette,
            device_max,
            (max_filter_w, max_filter_h),
            &resolved_filters,
            None,
            persistent.texture_id(),
            persistent_view_id,
            persistent_tex_size,
            TargetOpacityClass::OpaqueScanout,
            None,
            None,
            recorder,
            &mut glyph_fallbacks,
            &mut tile_budget,
        )?;
        persistent.set_last_encoded_rects(full_phys_rect);
        persistent.set_pending_frame_pure_sdf(resolved_filters.is_empty() && full_pure);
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
        self.images.stats()
    }

    /// 为这一帧绘制到的图像准备纹理（含 GPU Mipmap 链生成）与外部租约。
    fn sync_image_textures<R: CommandRecorder>(
        &mut self,
        frame: &PaintFrame,
        recorder: &mut R,
    ) -> Result<(), RenderError> {
        let linear_sampler = self.sdf_atlas.ensure_shared_samplers(&self.backend).linear;
        self.images
            .sync_frame(&self.backend, linear_sampler, frame, recorder)
    }
}
