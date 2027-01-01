//! 任意深度离屏隔离图层池、全部 16 种 W3C 混合模式、`SrcIn`、UNORM/FP16 分离
//! `Compose::Plus`/`PlusLighter` 与槽位安全离屏高斯模糊（`#![forbid(unsafe_code)]`）。
//!
//! 关键不变式：
//! - **零附件回读环**：凡需读取父目标像素的混合模式（15 种非 `Normal` `<blend-mode>`、`SrcIn`、
//!   破坏性 Porter-Duff、以及 `Rgba16Float` 目标上的 `Plus`/`PlusLighter`）一律经
//!   `copy_texture_region` 快照至独立暂存纹理后再执行 `fs_iso_blend_snapshot`（`BlendMode::Replace`），
//!   绝不采样当前绑定的颜色附件；
//! - **UNORM vs FP16 显式分流（ADR-0096）**：硬件 `One / One / Add` 仅允许在自动夹紧 `[0, 1]` 的
//!   UNORM 目标且无裁剪掩码时启用；`Rgba16Float` 目标强制走快照着色器路径执行 `Plus`（RGB 不夹紧、
//!   Alpha `min(a_s + a_d, 1.0)`）与 `PlusLighter`（RGB & Alpha 双向 `min(1.0, s + d)`）；
//! - **录制前定容单调 Uniform 分配**：每帧先预留足够动态偏移容量再按顺序追加，录制期绝不重分配
//!   或覆写既有偏移，与单提交多 `RenderPass` 无缝契合。

use vello_common::peniko::{BlendMode as PenikoBlendMode, Compose, Mix};
#[cfg(any(feature = "effects", feature = "shadows"))]
use zenui_gpu::{AddressMode, FilterMode, SamplerDescriptor, SamplerId};
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendComponent, BlendFactor, BlendMode, BlendOperation, BlendState,
    BufferDescriptor, BufferId, BufferUsages, ClearColor, ColorAttachment, ColorTargetState,
    ColorWrites, CommandRecorder, Extent3d, LoadOp, Origin3d, PrimitiveTopology, RectU32,
    RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor, RenderPipelineId,
    ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags, StaticBindLayoutDescriptor,
    StaticBindSlotEntry, StoreOp, TargetOpacityClass, TextureCopyOrigin, TextureDescriptor,
    TextureFormat, TextureId, TextureUsages, TextureViewId, TransientResourceRole,
};

use super::PlatformDevice;
use super::aot_shaders;
#[cfg(any(feature = "effects", feature = "shadows"))]
use super::aot_shaders::AotShaderEntry;
use super::clip_mask::DummyWhiteMask;
#[cfg(any(feature = "effects", feature = "shadows"))]
use super::filter_resources::{AtlasSlot, DIRECT_BLUR_MAX_SIGMA, EdgeMode, UniformStaging};

const ISO_BLEND_UBO_SIZE: u64 = 96;
#[cfg(any(feature = "effects", feature = "shadows"))]
const BLUR_UBO_SIZE: u64 = 288;
#[cfg(any(feature = "effects", feature = "shadows"))]
const SCALE_UBO_SIZE: u64 = 80;
const IDLE_RECLAIM_FRAMES: u32 = 60;
#[cfg(any(feature = "effects", feature = "shadows"))]
const MAX_BLUR_PYRAMID_LEVELS: usize = 6;

/// 单个隔离图层合成至父目标时选用的精确执行策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LayerCompositeStrategy {
    /// 硬件 `PremultipliedSrcOver`（零快照拷贝，支持 `opacity` 与可选 `R8Unorm` 裁剪掩码）。
    HardwareSrcOver,
    /// 硬件 `One / One / Add`（仅限 UNORM 自动夹紧目标且无裁剪掩码；`Rgba16Float` 上严格禁用）。
    HardwareUnormPlus,
    /// 乒乓快照 + `isolation_blend.wgsl`（`BlendMode::Replace`，覆盖全部 16 种 W3C `<blend-mode>`、
    /// `SrcIn`、破坏性 Porter-Duff 以及 `Rgba16Float` `Plus`/`PlusLighter`）。
    SnapshotShaderBlend,
}

/// 按目标格式、混合/合成模式与裁剪掩码状态选择严格无回读环且符合 UNORM/FP16 契约的合成策略。
#[must_use]
pub(crate) const fn select_layer_composite_strategy(
    format: TextureFormat,
    blend: PenikoBlendMode,
    has_clip_mask: bool,
) -> LayerCompositeStrategy {
    if matches!(blend.mix, Mix::Normal) {
        match blend.compose {
            Compose::SrcOver => return LayerCompositeStrategy::HardwareSrcOver,
            Compose::Plus | Compose::PlusLighter if format.is_unorm_color() && !has_clip_mask => {
                return LayerCompositeStrategy::HardwareUnormPlus;
            }
            _ => {}
        }
    }
    LayerCompositeStrategy::SnapshotShaderBlend
}

/// 判定给定混合模式在 `format` 下是否需要读取父目标像素。
#[must_use]
pub(crate) const fn strategy_needs_backdrop(strategy: LayerCompositeStrategy) -> bool {
    matches!(strategy, LayerCompositeStrategy::SnapshotShaderBlend)
}

/// 判定某 `Compose` 模式在子图层透明处是否会改变父目标（如 `SrcIn`/`Copy`/`Clear`），
/// 决定合成矩形必须覆盖整张父表面还是仅覆盖子图层紧包围盒。
#[must_use]
pub(crate) const fn compose_is_destructive_for_format(
    format: TextureFormat,
    blend: PenikoBlendMode,
) -> bool {
    match blend.compose {
        Compose::SrcOver | Compose::Dest | Compose::DestOver | Compose::SrcAtop => false,
        Compose::Plus => false,
        // FP16 下 `PlusLighter` 对子图透明处的高光父像素（`> 1.0`）也会夹紧至 `1.0`。
        Compose::PlusLighter => format.is_float(),
        Compose::Clear
        | Compose::Copy
        | Compose::SrcIn
        | Compose::DestIn
        | Compose::SrcOut
        | Compose::DestOut
        | Compose::DestAtop
        | Compose::Xor => true,
    }
}

pub(crate) const fn encode_mix_mode(mix: Mix) -> u32 {
    match mix {
        Mix::Normal => 0,
        Mix::Multiply => 1,
        Mix::Screen => 2,
        Mix::Overlay => 3,
        Mix::Darken => 4,
        Mix::Lighten => 5,
        Mix::ColorDodge => 6,
        Mix::ColorBurn => 7,
        Mix::HardLight => 8,
        Mix::SoftLight => 9,
        Mix::Difference => 10,
        Mix::Exclusion => 11,
        Mix::Hue => 12,
        Mix::Saturation => 13,
        Mix::Color => 14,
        Mix::Luminosity => 15,
    }
}

pub(crate) const fn encode_compose_mode(compose: Compose) -> u32 {
    match compose {
        Compose::Clear => 0,
        Compose::Copy => 1,
        Compose::Dest => 2,
        Compose::SrcOver => 3,
        Compose::DestOver => 4,
        Compose::SrcIn => 5,
        Compose::DestIn => 6,
        Compose::SrcOut => 7,
        Compose::DestOut => 8,
        Compose::SrcAtop => 9,
        Compose::DestAtop => 10,
        Compose::Xor => 11,
        Compose::Plus => 12,
        Compose::PlusLighter => 13,
    }
}

/// 单次离屏隔离图层合成描述。
#[derive(Clone, Copy, Debug)]
pub(crate) struct LayerCompositeDesc {
    /// 父目标物理纹理（快照拷贝源；仅 `SnapshotShaderBlend` 需要）。
    pub(crate) parent_texture: Option<TextureId>,
    /// 父目标颜色附件视图。
    pub(crate) parent_view: TextureViewId,
    /// 父目标物理像素尺寸。
    pub(crate) parent_size: (u32, u32),
    /// 父目标渲染通道的不透明度类别。
    pub(crate) parent_opacity_class: TargetOpacityClass,
    /// 在父目标坐标系中待合成的区域 `[x0, y0, x1, y1]`（整数物理像素）。
    pub(crate) dst_rect: [u32; 4],
    /// 子图层纹理视图。
    pub(crate) child_view: TextureViewId,
    /// 子图层在父目标坐标系中的起点 `(x, y)`。
    pub(crate) child_origin: [f32; 2],
    /// 子图层有效内容宽高 `(w, h)`。
    pub(crate) child_content_size: (u32, u32),
    /// 子图层内容是否带有 1px 透明保护环偏移（模糊滤波输出层为 `true`）。
    pub(crate) child_has_1px_gutter: bool,
    /// 可选 `R8Unorm` 裁剪掩码视图及参数 `(view, screen_rect, slot_offset)`。
    pub(crate) clip_mask: Option<(TextureViewId, [f32; 4], [f32; 2])>,
    /// 组不透明度 `[0..1]`。
    pub(crate) opacity: f32,
    /// W3C 混合与 Porter-Duff 合成模式。
    pub(crate) blend: PenikoBlendMode,
}

/// 经 [`TransientResourceRole::IsolationLayer`] 池化管理的离屏图层纹理。
pub(super) struct PooledIsoTex {
    device: PlatformDevice,
    pub(super) texture: TextureId,
    pub(super) view: TextureViewId,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) format: TextureFormat,
}

impl Drop for PooledIsoTex {
    fn drop(&mut self) {
        self.device
            .release_transient_texture(self.texture, self.view);
    }
}

impl PooledIsoTex {
    fn create(device: &PlatformDevice, format: TextureFormat, w: u32, h: u32, label: &str) -> Self {
        let width = w.max(1);
        let height = h.max(1);
        let (texture, view) = device
            .acquire_transient_texture(
                TransientResourceRole::IsolationLayer,
                &TextureDescriptor::d2(
                    Some(label),
                    width,
                    height,
                    format,
                    TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_SRC
                        | TextureUsages::COPY_DST,
                ),
            )
            .expect("pooled isolation layer texture");
        Self {
            device: device.clone(),
            texture,
            view,
            width,
            height,
            format,
        }
    }

    fn matches_at_least(&self, format: TextureFormat, min_w: u32, min_h: u32) -> bool {
        self.format == format
            && self.width >= min_w
            && self.height >= min_h
            && self.width <= min_w.saturating_mul(2).max(256)
            && self.height <= min_h.saturating_mul(2).max(256)
    }
}

/// 任意嵌套深度隔离图层栈、W3C 16 混合模式合成器与槽位安全高斯模糊引擎（严格子先父后析构）。
pub(crate) struct IsolationLayerEngine {
    device: PlatformDevice,
    format: TextureFormat,
    iso_ubo_bgl: BindSlotLayoutId,
    iso_tex_bgl: BindSlotLayoutId,
    snapshot_blend_pipeline: Option<RenderPipelineId>,
    hw_src_over_pipeline: Option<RenderPipelineId>,
    hw_unorm_plus_pipeline: Option<RenderPipelineId>,
    // 槽位安全硬件双线性高斯模糊（与 `filter_pipeline.rs` 共用单源 WGSL 与核权重算法）。
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_sampler: Option<SamplerId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_ubo_bgl: Option<BindSlotLayoutId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    scale_ubo_bgl: Option<BindSlotLayoutId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_tex_bgl: Option<BindSlotLayoutId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_pipeline: Option<RenderPipelineId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    scale_pipeline: Option<RenderPipelineId>,
    // 录制前定容单调动态偏移 Uniform 缓冲（杜绝录制期重分配或覆盖前序 Pass 偏移）。
    ubo_align: u64,
    iso_ubo_buffer: Option<BufferId>,
    iso_ubo_cap: u64,
    iso_ubo_bg: Option<BindGroupId>,
    iso_ubo_staging: Vec<u8>,
    iso_ubo_uploaded_len: usize,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_ubo_buffer: Option<BufferId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_ubo_cap: u64,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_ubo_bg: Option<BindGroupId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    scale_ubo_bg: Option<BindGroupId>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_staging: UniformStaging,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_ubo_uploaded_len: usize,
    // 帧内临时绑定组、溢块退役动态 UBO 与因帧内扩容退役的纹理（提交前保活、下帧初或析构时先毁绑定组再释底层资源）。
    ephemeral_bgs: Vec<BindGroupId>,
    retired_ubo_chunks: Vec<(BindGroupId, Option<BindGroupId>, BufferId)>,
    retired_textures: Vec<PooledIsoTex>,
    // 任意深度离屏图层纹理池 + 乒乓快照 + 高斯模糊暂存。
    layer_pool: Vec<PooledIsoTex>,
    snapshot_tex: Option<PooledIsoTex>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_scratch_a: Option<PooledIsoTex>,
    #[cfg(any(feature = "effects", feature = "shadows"))]
    blur_scratch_b: Option<PooledIsoTex>,
    dummy_white: DummyWhiteMask,
    idle_frames: u32,
}

impl Drop for IsolationLayerEngine {
    fn drop(&mut self) {
        self.clear_ephemeral_bgs();
        for p in [
            self.snapshot_blend_pipeline,
            self.hw_src_over_pipeline,
            self.hw_unorm_plus_pipeline,
        ]
        .into_iter()
        .flatten()
        {
            self.device.destroy_render_pipeline(p);
        }
        #[cfg(any(feature = "effects", feature = "shadows"))]
        for p in [self.blur_pipeline, self.scale_pipeline]
            .into_iter()
            .flatten()
        {
            self.device.destroy_render_pipeline(p);
        }
        if let Some(bg) = self.iso_ubo_bg {
            self.device.destroy_bind_group(bg);
        }
        #[cfg(any(feature = "effects", feature = "shadows"))]
        for bg in [self.blur_ubo_bg, self.scale_ubo_bg].into_iter().flatten() {
            self.device.destroy_bind_group(bg);
        }
        if let Some(buf) = self.iso_ubo_buffer {
            self.device.destroy_buffer(buf);
        }
        #[cfg(any(feature = "effects", feature = "shadows"))]
        if let Some(buf) = self.blur_ubo_buffer {
            self.device.destroy_buffer(buf);
        }
        #[cfg(any(feature = "effects", feature = "shadows"))]
        if let Some(s) = self.blur_sampler.take() {
            self.device.destroy_sampler(s);
        }
        self.layer_pool.clear();
        self.snapshot_tex = None;
        #[cfg(any(feature = "effects", feature = "shadows"))]
        {
            self.blur_scratch_a = None;
            self.blur_scratch_b = None;
        }
        self.device.destroy_bind_slot_layout(self.iso_ubo_bgl);
        self.device.destroy_bind_slot_layout(self.iso_tex_bgl);
        #[cfg(any(feature = "effects", feature = "shadows"))]
        for bgl in [self.blur_ubo_bgl, self.scale_ubo_bgl, self.blur_tex_bgl]
            .into_iter()
            .flatten()
        {
            self.device.destroy_bind_slot_layout(bgl);
        }
    }
}

impl IsolationLayerEngine {
    pub(crate) fn new(device: &PlatformDevice, format: TextureFormat) -> Self {
        let min_align = device
            .capabilities()
            .min_uniform_buffer_offset_alignment
            .max(256);
        let iso_ubo_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui iso blend ubo bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
                        min_size: ISO_BLEND_UBO_SIZE,
                    },
                }],
            })
            .expect("iso blend ubo bgl");
        let iso_tex_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui iso blend tex bgl"),
                entries: &[
                    StaticBindSlotEntry {
                        binding: 0,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: false },
                    },
                    StaticBindSlotEntry {
                        binding: 1,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: false },
                    },
                    StaticBindSlotEntry {
                        binding: 2,
                        visibility: ShaderStageFlags::FRAGMENT,
                        kind: BindingSlotKind::Texture2d { filterable: false },
                    },
                ],
            })
            .expect("iso blend tex bgl");

        Self {
            device: device.clone(),
            format,
            iso_ubo_bgl,
            iso_tex_bgl,
            snapshot_blend_pipeline: None,
            hw_src_over_pipeline: None,
            hw_unorm_plus_pipeline: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_sampler: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_ubo_bgl: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            scale_ubo_bgl: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_tex_bgl: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_pipeline: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            scale_pipeline: None,
            ubo_align: u64::from(min_align),
            iso_ubo_buffer: None,
            iso_ubo_cap: 0,
            iso_ubo_bg: None,
            iso_ubo_staging: Vec::with_capacity(1024),
            iso_ubo_uploaded_len: 0,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_ubo_buffer: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_ubo_cap: 0,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_ubo_bg: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            scale_ubo_bg: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_staging: UniformStaging::new(min_align),
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_ubo_uploaded_len: 0,
            ephemeral_bgs: Vec::new(),
            retired_ubo_chunks: Vec::new(),
            retired_textures: Vec::new(),
            layer_pool: Vec::new(),
            snapshot_tex: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_scratch_a: None,
            #[cfg(any(feature = "effects", feature = "shadows"))]
            blur_scratch_b: None,
            dummy_white: DummyWhiteMask::new(device),
            idle_frames: 0,
        }
    }

    pub(crate) fn clear_ephemeral_bgs(&mut self) {
        // 严格子先父后：先销毁所有引用帧内临时视图与退役动态 UBO 的绑定组，再释放退役缓冲与纹理。
        for bg in self.ephemeral_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        for (bg0, bg1, buf) in self.retired_ubo_chunks.drain(..) {
            self.device.destroy_bind_group(bg0);
            if let Some(b1) = bg1 {
                self.device.destroy_bind_group(b1);
            }
            self.device.destroy_buffer(buf);
        }
        self.retired_textures.clear();
    }

    /// 帧初复位单调动态 UBO 暂存并释放上帧退役绑定组、缓冲与纹理（每帧严格调用一次）。
    pub(crate) fn begin_frame(&mut self) {
        self.clear_ephemeral_bgs();
        self.iso_ubo_staging.clear();
        self.iso_ubo_uploaded_len = 0;
        #[cfg(any(feature = "effects", feature = "shadows"))]
        {
            self.blur_staging.clear();
            self.blur_ubo_uploaded_len = 0;
        }
    }

    pub(crate) fn note_idle_frame(&mut self) {
        self.begin_frame();
        #[cfg(any(feature = "effects", feature = "shadows"))]
        let has_blur_scratch = self.blur_scratch_a.is_some() || self.blur_scratch_b.is_some();
        #[cfg(not(any(feature = "effects", feature = "shadows")))]
        let has_blur_scratch = false;
        if !self.layer_pool.is_empty() || self.snapshot_tex.is_some() || has_blur_scratch {
            self.idle_frames = self.idle_frames.saturating_add(1);
            if self.idle_frames >= IDLE_RECLAIM_FRAMES {
                self.layer_pool.clear();
                self.snapshot_tex = None;
                #[cfg(any(feature = "effects", feature = "shadows"))]
                {
                    self.blur_scratch_a = None;
                    self.blur_scratch_b = None;
                }
                self.idle_frames = 0;
            }
        }
    }

    /// 为单次隔离层分派预留连续动态 UBO 余量；支持同帧多次调用，超容时刷出并延迟退役旧块，绝不破坏已录制 Pass。
    pub(crate) fn reserve_budget(&mut self, add_blend_ops: usize, add_blur_passes: usize) {
        self.idle_frames = 0;
        if add_blend_ops > 0 {
            let cur = (self.iso_ubo_staging.len() as u64).next_multiple_of(self.ubo_align);
            let add_bytes = ((add_blend_ops as u64) * self.ubo_align).max(self.ubo_align);
            if self.iso_ubo_buffer.is_none() || cur.saturating_add(add_bytes) > self.iso_ubo_cap {
                if self.iso_ubo_uploaded_len < self.iso_ubo_staging.len()
                    && let Some(old_buf) = self.iso_ubo_buffer
                {
                    let slice = &self.iso_ubo_staging[self.iso_ubo_uploaded_len..];
                    self.device
                        .write_buffer(old_buf, self.iso_ubo_uploaded_len as u64, slice)
                        .expect("iso spilled blend ubo upload");
                }
                if let (Some(old_bg), Some(old_buf)) =
                    (self.iso_ubo_bg.take(), self.iso_ubo_buffer.take())
                {
                    self.retired_ubo_chunks.push((old_bg, None, old_buf));
                }
                let new_cap = add_bytes
                    .max(self.iso_ubo_cap.saturating_mul(2))
                    .next_power_of_two();
                let buf = self
                    .device
                    .create_buffer(&BufferDescriptor {
                        label: Some("zenui iso blend dynamic ubo"),
                        size: new_cap,
                        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                    })
                    .expect("iso blend ubo");
                let bg = self
                    .device
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui iso blend ubo bg"),
                        layout: self.iso_ubo_bgl,
                        entries: &[BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::Buffer {
                                buffer: buf,
                                offset: 0,
                                size: Some(ISO_BLEND_UBO_SIZE),
                            },
                        }],
                    })
                    .expect("iso blend ubo bg");
                self.iso_ubo_buffer = Some(buf);
                self.iso_ubo_bg = Some(bg);
                self.iso_ubo_cap = new_cap;
                self.iso_ubo_staging.clear();
                self.iso_ubo_uploaded_len = 0;
            }
        }

        #[cfg(not(any(feature = "effects", feature = "shadows")))]
        let _ = add_blur_passes;
        #[cfg(any(feature = "effects", feature = "shadows"))]
        if add_blur_passes > 0 {
            self.ensure_blur_pipelines();
            let stride = BLUR_UBO_SIZE.next_multiple_of(self.ubo_align);
            let cur = (self.blur_staging.as_bytes().len() as u64).next_multiple_of(self.ubo_align);
            let add_bytes = ((add_blur_passes as u64) * stride).max(stride);
            if self.blur_ubo_buffer.is_none() || cur.saturating_add(add_bytes) > self.blur_ubo_cap {
                let bytes = self.blur_staging.as_bytes();
                if self.blur_ubo_uploaded_len < bytes.len()
                    && let Some(old_buf) = self.blur_ubo_buffer
                {
                    let slice = &bytes[self.blur_ubo_uploaded_len..];
                    self.device
                        .write_buffer(old_buf, self.blur_ubo_uploaded_len as u64, slice)
                        .expect("iso spilled blur ubo upload");
                }
                if let (Some(old_bg), old_sbg, Some(old_buf)) = (
                    self.blur_ubo_bg.take(),
                    self.scale_ubo_bg.take(),
                    self.blur_ubo_buffer.take(),
                ) {
                    self.retired_ubo_chunks.push((old_bg, old_sbg, old_buf));
                }
                let new_cap = add_bytes
                    .max(self.blur_ubo_cap.saturating_mul(2))
                    .next_power_of_two();
                let buf = self
                    .device
                    .create_buffer(&BufferDescriptor {
                        label: Some("zenui iso blur dynamic ubo"),
                        size: new_cap,
                        usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                    })
                    .expect("iso blur ubo");
                let sampler = self.blur_sampler.expect("blur sampler ready");
                let blur_bg = self
                    .device
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui iso blur ubo bg"),
                        layout: self.blur_ubo_bgl.expect("blur bgl ready"),
                        entries: &[
                            BindSlotEntry {
                                binding: 0,
                                resource: BindSlotResource::Buffer {
                                    buffer: buf,
                                    offset: 0,
                                    size: Some(BLUR_UBO_SIZE),
                                },
                            },
                            BindSlotEntry {
                                binding: 1,
                                resource: BindSlotResource::Sampler(sampler),
                            },
                        ],
                    })
                    .expect("iso blur ubo bg");
                let scale_bg = self
                    .device
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui iso scale ubo bg"),
                        layout: self.scale_ubo_bgl.expect("scale bgl ready"),
                        entries: &[
                            BindSlotEntry {
                                binding: 0,
                                resource: BindSlotResource::Buffer {
                                    buffer: buf,
                                    offset: 0,
                                    size: Some(SCALE_UBO_SIZE),
                                },
                            },
                            BindSlotEntry {
                                binding: 1,
                                resource: BindSlotResource::Sampler(sampler),
                            },
                        ],
                    })
                    .expect("iso scale ubo bg");
                self.blur_ubo_buffer = Some(buf);
                self.blur_ubo_bg = Some(blur_bg);
                self.scale_ubo_bg = Some(scale_bg);
                self.blur_ubo_cap = new_cap;
                self.blur_staging.clear();
                self.blur_ubo_uploaded_len = 0;
            }
        }
    }

    /// 增量上传本批次新追加的混合与模糊 Uniform 切片（严格在命令提交之前生效且绝不覆写已上传片段）。
    pub(crate) fn flush_staged_uniforms(&mut self) {
        if self.iso_ubo_uploaded_len < self.iso_ubo_staging.len()
            && let Some(buf) = self.iso_ubo_buffer
        {
            debug_assert!((self.iso_ubo_staging.len() as u64) <= self.iso_ubo_cap);
            let slice = &self.iso_ubo_staging[self.iso_ubo_uploaded_len..];
            self.device
                .write_buffer(buf, self.iso_ubo_uploaded_len as u64, slice)
                .expect("iso blend ubo upload");
            self.iso_ubo_uploaded_len = self.iso_ubo_staging.len();
        }
        #[cfg(any(feature = "effects", feature = "shadows"))]
        {
            let blur_bytes = self.blur_staging.as_bytes();
            if self.blur_ubo_uploaded_len < blur_bytes.len()
                && let Some(buf) = self.blur_ubo_buffer
            {
                debug_assert!((blur_bytes.len() as u64) <= self.blur_ubo_cap);
                let slice = &blur_bytes[self.blur_ubo_uploaded_len..];
                self.device
                    .write_buffer(buf, self.blur_ubo_uploaded_len as u64, slice)
                    .expect("iso blur ubo upload");
                self.blur_ubo_uploaded_len = blur_bytes.len();
            }
        }
    }

    /// 为嵌套深度 `depth` 获取或扩容隔离图层纹理，返回 `(texture, view, (tex_w, tex_h))`。
    pub(crate) fn ensure_layer_slot(
        &mut self,
        depth: usize,
        min_w: u32,
        min_h: u32,
    ) -> (TextureId, TextureViewId, (u32, u32)) {
        let req_w = min_w.max(1);
        let req_h = min_h.max(1);
        while self.layer_pool.len() <= depth {
            self.layer_pool.push(PooledIsoTex::create(
                &self.device,
                self.format,
                req_w,
                req_h,
                "zenui isolation layer",
            ));
        }
        if !self.layer_pool[depth].matches_at_least(self.format, req_w, req_h) {
            let old = std::mem::replace(
                &mut self.layer_pool[depth],
                PooledIsoTex::create(
                    &self.device,
                    self.format,
                    req_w,
                    req_h,
                    "zenui isolation layer",
                ),
            );
            self.retired_textures.push(old);
        }
        let t = &self.layer_pool[depth];
        (t.texture, t.view, (t.width, t.height))
    }

    fn ensure_snapshot_tex(&mut self, w: u32, h: u32) -> (TextureId, TextureViewId) {
        let reuse = self
            .snapshot_tex
            .as_ref()
            .is_some_and(|t| t.matches_at_least(self.format, w, h));
        if !reuse
            && let Some(old) = self.snapshot_tex.replace(PooledIsoTex::create(
                &self.device,
                self.format,
                w,
                h,
                "zenui isolation backdrop snapshot",
            ))
        {
            self.retired_textures.push(old);
        }
        let s = self.snapshot_tex.as_ref().expect("snapshot ready");
        (s.texture, s.view)
    }

    fn ensure_snapshot_blend_pipeline(&mut self) -> RenderPipelineId {
        *self.snapshot_blend_pipeline.get_or_insert_with(|| {
            self.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("zenui iso snapshot blend pipeline"),
                    bind_slot_layouts: &[self.iso_ubo_bgl, self.iso_tex_bgl],
                    root_constants_bytes: 0,
                    shader: ShaderModuleDescriptor {
                        label: Some("zenui iso blend shader"),
                        source: ShaderSourcePayload::Aot(
                            aot_shaders::ISOLATION_BLEND.payload_for_entries(
                                Some("vs_iso_blend"),
                                Some("fs_iso_blend_snapshot"),
                            ),
                        ),
                        vertex_entry: Some("vs_iso_blend"),
                        fragment_entry: Some("fs_iso_blend_snapshot"),
                        compute_entry: None,
                        sha256: Some(aot_shaders::ISOLATION_BLEND.artifact_sha256),
                    },
                    vertex_buffers: &[],
                    topology: PrimitiveTopology::TriangleStrip,
                    color_targets: &[ColorTargetState {
                        format: self.format,
                        blend: BlendMode::Replace,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                })
                .expect("iso snapshot blend pipeline")
        })
    }

    fn ensure_hw_src_over_pipeline(&mut self) -> RenderPipelineId {
        *self.hw_src_over_pipeline.get_or_insert_with(|| {
            self.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("zenui iso hw src_over pipeline"),
                    bind_slot_layouts: &[self.iso_ubo_bgl, self.iso_tex_bgl],
                    root_constants_bytes: 0,
                    shader: ShaderModuleDescriptor {
                        label: Some("zenui iso direct shader"),
                        source: ShaderSourcePayload::Aot(
                            aot_shaders::ISOLATION_BLEND
                                .payload_for_entries(Some("vs_iso_blend"), Some("fs_iso_direct")),
                        ),
                        vertex_entry: Some("vs_iso_blend"),
                        fragment_entry: Some("fs_iso_direct"),
                        compute_entry: None,
                        sha256: Some(aot_shaders::ISOLATION_BLEND.artifact_sha256),
                    },
                    vertex_buffers: &[],
                    topology: PrimitiveTopology::TriangleStrip,
                    color_targets: &[ColorTargetState {
                        format: self.format,
                        blend: BlendMode::PremultipliedSrcOver,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                })
                .expect("iso hw src_over pipeline")
        })
    }

    fn ensure_hw_unorm_plus_pipeline(&mut self) -> RenderPipelineId {
        debug_assert!(
            self.format.is_unorm_color(),
            "Hardware One/One/Add Plus blend is forbidden on floating-point targets"
        );
        *self.hw_unorm_plus_pipeline.get_or_insert_with(|| {
            let plus_state = BlendState {
                color: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
                alpha: BlendComponent {
                    src_factor: BlendFactor::One,
                    dst_factor: BlendFactor::One,
                    operation: BlendOperation::Add,
                },
            };
            self.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("zenui iso hw unorm plus pipeline"),
                    bind_slot_layouts: &[self.iso_ubo_bgl, self.iso_tex_bgl],
                    root_constants_bytes: 0,
                    shader: ShaderModuleDescriptor {
                        label: Some("zenui iso direct shader"),
                        source: ShaderSourcePayload::Aot(
                            aot_shaders::ISOLATION_BLEND
                                .payload_for_entries(Some("vs_iso_blend"), Some("fs_iso_direct")),
                        ),
                        vertex_entry: Some("vs_iso_blend"),
                        fragment_entry: Some("fs_iso_direct"),
                        compute_entry: None,
                        sha256: Some(aot_shaders::ISOLATION_BLEND.artifact_sha256),
                    },
                    vertex_buffers: &[],
                    topology: PrimitiveTopology::TriangleStrip,
                    color_targets: &[ColorTargetState {
                        format: self.format,
                        blend: BlendMode::Custom(plus_state),
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                })
                .expect("iso hw unorm plus pipeline")
        })
    }

    #[cfg(any(feature = "effects", feature = "shadows"))]
    fn ensure_blur_pipelines(&mut self) {
        if self.blur_pipeline.is_some() {
            return;
        }
        let sampler = self
            .device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui iso blur linear sampler"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Nearest,
            })
            .expect("iso blur sampler");
        let make_bgl = |label: &str, min_size: u64| {
            self.device
                .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                    label: Some(label),
                    entries: &[
                        StaticBindSlotEntry {
                            binding: 0,
                            visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                            kind: BindingSlotKind::UniformBuffer {
                                dynamic_offset: true,
                                min_size,
                            },
                        },
                        StaticBindSlotEntry {
                            binding: 1,
                            visibility: ShaderStageFlags::FRAGMENT,
                            kind: BindingSlotKind::Sampler,
                        },
                    ],
                })
                .expect("iso blur ubo bgl")
        };
        let blur_ubo_bgl = make_bgl("zenui iso blur ubo bgl", BLUR_UBO_SIZE);
        let scale_ubo_bgl = make_bgl("zenui iso scale ubo bgl", SCALE_UBO_SIZE);
        let blur_tex_bgl = self
            .device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui iso blur tex bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: true },
                }],
            })
            .expect("iso blur tex bgl");

        let make_pipe = |label: &str, shader: &AotShaderEntry, u_bgl: BindSlotLayoutId| {
            self.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some(label),
                    bind_slot_layouts: &[u_bgl, blur_tex_bgl],
                    root_constants_bytes: 0,
                    shader: ShaderModuleDescriptor {
                        label: Some(label),
                        source: ShaderSourcePayload::Aot(shader.payload()),
                        vertex_entry: Some("vs_main"),
                        fragment_entry: Some("fs_main"),
                        compute_entry: None,
                        sha256: Some(shader.artifact_sha256),
                    },
                    vertex_buffers: &[],
                    topology: PrimitiveTopology::TriangleStrip,
                    color_targets: &[ColorTargetState {
                        format: self.format,
                        blend: BlendMode::Replace,
                        write_mask: ColorWrites::ALL,
                    }],
                    depth_stencil: None,
                })
                .expect("iso blur pipeline")
        };
        self.blur_pipeline = Some(make_pipe(
            "zenui iso blur 1d",
            &aot_shaders::FILTER_BLUR,
            blur_ubo_bgl,
        ));
        self.scale_pipeline = Some(make_pipe(
            "zenui iso scale",
            &aot_shaders::FILTER_SCALE,
            scale_ubo_bgl,
        ));
        self.blur_sampler = Some(sampler);
        self.blur_ubo_bgl = Some(blur_ubo_bgl);
        self.scale_ubo_bgl = Some(scale_ubo_bgl);
        self.blur_tex_bgl = Some(blur_tex_bgl);
    }

    fn push_iso_ubo(
        &mut self,
        desc: &LayerCompositeDesc,
        backdrop_offset: [f32; 2],
        clip_rect: [f32; 4],
        clip_offset: [f32; 2],
        has_clip: bool,
        has_backdrop: bool,
    ) -> u32 {
        let cur = self.iso_ubo_staging.len() as u64;
        let aligned = cur.next_multiple_of(self.ubo_align);
        self.iso_ubo_staging.resize(aligned as usize, 0);
        let pw = desc.parent_size.0.max(1) as f32;
        let ph = desc.parent_size.1.max(1) as f32;
        for f in [
            desc.dst_rect[0] as f32,
            desc.dst_rect[1] as f32,
            desc.dst_rect[2] as f32,
            desc.dst_rect[3] as f32,
            2.0 / pw,
            2.0 / ph,
            pw,
            ph,
            desc.child_origin[0],
            desc.child_origin[1],
            desc.child_content_size.0 as f32,
            desc.child_content_size.1 as f32,
            backdrop_offset[0],
            backdrop_offset[1],
            clip_offset[0],
            clip_offset[1],
            clip_rect[0],
            clip_rect[1],
            clip_rect[2],
            clip_rect[3],
        ] {
            self.iso_ubo_staging.extend_from_slice(&f.to_le_bytes());
        }
        let flags = u32::from(has_clip)
            | (u32::from(desc.child_has_1px_gutter) << 1)
            | (u32::from(has_backdrop) << 2);
        for u in [
            encode_compose_mode(desc.blend.compose),
            encode_mix_mode(desc.blend.mix),
            desc.opacity.clamp(0.0, 1.0).to_bits(),
            flags,
        ] {
            self.iso_ubo_staging.extend_from_slice(&u.to_le_bytes());
        }
        aligned as u32
    }

    /// 将子隔离图层按 W3C 混合/合成规则与可选 `R8Unorm` 裁剪掩码合成至父目标，返回实际选用的策略。
    pub(crate) fn encode_composite(
        &mut self,
        recorder: &mut impl CommandRecorder,
        desc: &LayerCompositeDesc,
    ) -> LayerCompositeStrategy {
        let x0 = desc.dst_rect[0].min(desc.parent_size.0);
        let y0 = desc.dst_rect[1].min(desc.parent_size.1);
        let x1 = desc.dst_rect[2].min(desc.parent_size.0);
        let y1 = desc.dst_rect[3].min(desc.parent_size.1);
        let w = x1.saturating_sub(x0);
        let h = y1.saturating_sub(y0);
        let has_clip = desc.clip_mask.is_some();
        let strategy = select_layer_composite_strategy(self.format, desc.blend, has_clip);
        if w == 0 || h == 0 {
            return strategy;
        }

        let mut clamped_desc = *desc;
        clamped_desc.dst_rect = [x0, y0, x1, y1];

        let (backdrop_view, backdrop_offset) =
            if strategy == LayerCompositeStrategy::SnapshotShaderBlend {
                let parent_tex = desc
                    .parent_texture
                    .expect("SnapshotShaderBlend requires copyable parent_texture");
                let (snap_tex, snap_view) = self.ensure_snapshot_tex(w, h);
                recorder.copy_texture_region(
                    TextureCopyOrigin {
                        texture: parent_tex,
                        mip_level: 0,
                        origin: Origin3d::d2(x0, y0),
                    },
                    TextureCopyOrigin {
                        texture: snap_tex,
                        mip_level: 0,
                        origin: Origin3d::ZERO,
                    },
                    Extent3d::d2(w, h),
                );
                (snap_view, [-(x0 as f32), -(y0 as f32)])
            } else {
                (self.dummy_white.view(), [0.0, 0.0])
            };

        let (clip_view, clip_rect, clip_offset) = match desc.clip_mask {
            Some((v, r, off)) => (v, r, off),
            None => (self.dummy_white.view(), [0.0; 4], [0.0, 0.0]),
        };

        let has_backdrop = strategy == LayerCompositeStrategy::SnapshotShaderBlend;
        let ubo_off = self.push_iso_ubo(
            &clamped_desc,
            backdrop_offset,
            clip_rect,
            clip_offset,
            has_clip,
            has_backdrop,
        );
        let pipeline = match strategy {
            LayerCompositeStrategy::HardwareSrcOver => self.ensure_hw_src_over_pipeline(),
            LayerCompositeStrategy::HardwareUnormPlus => self.ensure_hw_unorm_plus_pipeline(),
            LayerCompositeStrategy::SnapshotShaderBlend => self.ensure_snapshot_blend_pipeline(),
        };
        let tex_bg = self
            .device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui iso blend tex bg"),
                layout: self.iso_tex_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::TextureView(desc.child_view),
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(backdrop_view),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::TextureView(clip_view),
                    },
                ],
            })
            .expect("iso blend tex bg");
        self.ephemeral_bgs.push(tex_bg);

        let att = ColorAttachment {
            view: desc.parent_view,
            load_op: LoadOp::Load,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui iso layer composite pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: desc.parent_opacity_class,
        });
        recorder.set_pipeline(pipeline);
        recorder.set_bind_slots(0, self.iso_ubo_bg.expect("iso ubo bg ready"), &[ubo_off]);
        recorder.set_bind_slots(1, tex_bg, &[]);
        recorder.draw(0..4, 0..1);
        recorder.end_render_pass();

        strategy
    }

    /// 以 `BlendMode::Replace`（`Compose::Copy`）将离屏根层像素原样写回最终目标，避免半透明背景在 `SrcOver` 下被二次叠加。
    /// 当传入 `scissors` 时在 `LoadOp::Load` 通道内仅覆写指定脏矩形，保护持久目标脏区外像素零扰动。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_replace_blit(
        &mut self,
        recorder: &mut impl CommandRecorder,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        dst_rect: [u32; 4],
        dst_opacity_class: TargetOpacityClass,
        clear_dst: Option<ClearColor>,
        scissors: Option<&[[u32; 4]]>,
        src_view: TextureViewId,
        src_content_size: (u32, u32),
    ) {
        let x0 = dst_rect[0].min(dst_size.0);
        let y0 = dst_rect[1].min(dst_size.1);
        let x1 = dst_rect[2].min(dst_size.0);
        let y1 = dst_rect[3].min(dst_size.1);
        let load_op = if scissors.is_some() {
            LoadOp::Load
        } else {
            match clear_dst {
                Some(c) => LoadOp::Clear(c),
                None => LoadOp::Load,
            }
        };
        if x1 <= x0 || y1 <= y0 || scissors.is_some_and(|s| s.is_empty()) {
            if scissors.is_none() && clear_dst.is_some() {
                let att = ColorAttachment {
                    view: dst_view,
                    load_op,
                    store_op: StoreOp::Store,
                };
                recorder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("zenui iso root empty clear"),
                    color_attachments: &[att],
                    depth_stencil_attachment: None,
                    opacity_class: dst_opacity_class,
                });
                recorder.end_render_pass();
            }
            return;
        }
        let desc = LayerCompositeDesc {
            parent_texture: None,
            parent_view: dst_view,
            parent_size: dst_size,
            parent_opacity_class: dst_opacity_class,
            dst_rect: [x0, y0, x1, y1],
            child_view: src_view,
            child_origin: [0.0, 0.0],
            child_content_size: src_content_size,
            child_has_1px_gutter: false,
            clip_mask: None,
            opacity: 1.0,
            blend: PenikoBlendMode::new(Mix::Normal, Compose::Copy),
        };
        let dummy = self.dummy_white.view();
        let ubo_off = self.push_iso_ubo(&desc, [0.0, 0.0], [0.0; 4], [0.0, 0.0], false, false);
        let pipeline = self.ensure_snapshot_blend_pipeline();
        let tex_bg = self
            .device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui iso root replace tex bg"),
                layout: self.iso_tex_bgl,
                entries: &[
                    BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::TextureView(src_view),
                    },
                    BindSlotEntry {
                        binding: 1,
                        resource: BindSlotResource::TextureView(dummy),
                    },
                    BindSlotEntry {
                        binding: 2,
                        resource: BindSlotResource::TextureView(dummy),
                    },
                ],
            })
            .expect("iso root replace tex bg");
        self.ephemeral_bgs.push(tex_bg);

        let att = ColorAttachment {
            view: dst_view,
            load_op,
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui iso root replace blit pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: dst_opacity_class,
        });
        recorder.set_pipeline(pipeline);
        recorder.set_bind_slots(0, self.iso_ubo_bg.expect("iso ubo bg ready"), &[ubo_off]);
        recorder.set_bind_slots(1, tex_bg, &[]);
        if let Some(rects) = scissors {
            for &[sx, sy, sw, sh] in rects {
                if sw > 0 && sh > 0 {
                    recorder.set_scissor_rect(RectU32::new(sx, sy, sw, sh));
                    recorder.draw(0..4, 0..1);
                }
            }
        } else {
            recorder.draw(0..4, 0..1);
        }
        recorder.end_render_pass();
    }

    /// 计算单次分离高斯模糊（含必要时的 2× 降采样金字塔）所需的最大滤镜 Pass 数量，供录制前定容预留 UBO。
    #[cfg(any(feature = "effects", feature = "shadows"))]
    pub(crate) fn estimate_blur_passes(sigma_x: f32, sigma_y: f32) -> usize {
        let sx = if sigma_x.is_finite() && sigma_x > 0.05 {
            sigma_x
        } else {
            0.0
        };
        let sy = if sigma_y.is_finite() && sigma_y > 0.05 {
            sigma_y
        } else {
            0.0
        };
        if sx == 0.0 && sy == 0.0 {
            return 0;
        }
        let mut levels = 0usize;
        let mut max_s = sx.max(sy);
        while max_s > DIRECT_BLUR_MAX_SIGMA && levels < MAX_BLUR_PYRAMID_LEVELS {
            max_s *= 0.5;
            levels += 1;
        }
        // `levels` 次降采样 + 最多 2 次 1D 模糊 + `levels` 次升采样（或 1 次直接升采样）。
        levels * 2 + 2
    }

    #[cfg(not(any(feature = "effects", feature = "shadows")))]
    pub(crate) fn estimate_blur_passes(_sigma_x: f32, _sigma_y: f32) -> usize {
        0
    }

    /// 对位于 `src_view` 内 `[1..1+content_w, 1..1+content_h]`（四周已带 1px 零值 gutter）的离屏层执行
    /// 槽位安全硬件双线性可分离高斯模糊，并将结果写回 `src_view` 的 `[1..1+content_w, 1..1+content_h]`。
    #[cfg(any(feature = "effects", feature = "shadows"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_gaussian_blur_in_place(
        &mut self,
        recorder: &mut impl CommandRecorder,
        layer_view: TextureViewId,
        layer_tex_size: (u32, u32),
        content_w: u32,
        content_h: u32,
        sigma_x: f32,
        sigma_y: f32,
    ) {
        let sx = if sigma_x.is_finite() && sigma_x > 0.05 {
            sigma_x
        } else {
            0.0
        };
        let sy = if sigma_y.is_finite() && sigma_y > 0.05 {
            sigma_y
        } else {
            0.0
        };
        if (sx == 0.0 && sy == 0.0) || content_w == 0 || content_h == 0 {
            return;
        }
        self.ensure_blur_pipelines();

        let req_w = content_w + 2;
        let req_h = content_h + 2;
        let ensure_scratch =
            |slot: &mut Option<PooledIsoTex>, retired: &mut Vec<PooledIsoTex>, label: &str| {
                let ok = slot
                    .as_ref()
                    .is_some_and(|t| t.matches_at_least(self.format, req_w, req_h));
                if !ok
                    && let Some(old) = slot.replace(PooledIsoTex::create(
                        &self.device,
                        self.format,
                        req_w,
                        req_h,
                        label,
                    ))
                {
                    retired.push(old);
                }
                let t = slot.as_ref().expect("blur scratch ready");
                (t.view, (t.width, t.height))
            };
        let (view_a, size_a) = ensure_scratch(
            &mut self.blur_scratch_a,
            &mut self.retired_textures,
            "zenui iso blur scratch A",
        );
        let (view_b, size_b) = ensure_scratch(
            &mut self.blur_scratch_b,
            &mut self.retired_textures,
            "zenui iso blur scratch B",
        );

        let mut levels = 0usize;
        let mut eff_sx = sx;
        let mut eff_sy = sy;
        let mut cur_w = content_w;
        let mut cur_h = content_h;
        while eff_sx.max(eff_sy) > DIRECT_BLUR_MAX_SIGMA
            && levels < MAX_BLUR_PYRAMID_LEVELS
            && cur_w > 2
            && cur_h > 2
        {
            eff_sx *= 0.5;
            eff_sy *= 0.5;
            cur_w = cur_w.div_ceil(2).max(1);
            cur_h = cur_h.div_ceil(2).max(1);
            levels += 1;
        }

        let mut cur_view = layer_view;
        let mut cur_slot = AtlasSlot {
            x0: 1,
            y0: 1,
            width: content_w,
            height: content_h,
        };
        let mut ping_is_a = true;

        // 1. 可选 2× 盒式降采样金字塔（每级写入前清屏保证 1px 零值 gutter）。
        let mut level_dims = Vec::with_capacity(levels);
        let mut lw = content_w;
        let mut lh = content_h;
        for _ in 0..levels {
            level_dims.push((lw, lh));
            lw = lw.div_ceil(2).max(1);
            lh = lh.div_ceil(2).max(1);
            let (dst_view, dst_size) = if ping_is_a {
                (view_a, size_a)
            } else {
                (view_b, size_b)
            };
            let dst_slot = AtlasSlot {
                x0: 1,
                y0: 1,
                width: lw,
                height: lh,
            };
            self.encode_single_scale_pass(
                recorder, cur_view, cur_slot, dst_view, dst_size, dst_slot, true,
            );
            cur_view = dst_view;
            cur_slot = dst_slot;
            ping_is_a = !ping_is_a;
        }

        // 2. 分离 1D 线性配对硬件双线性高斯模糊（水平 + 垂直）。
        if eff_sx > 0.05 {
            let (dst_view, dst_size) = if ping_is_a {
                (view_a, size_a)
            } else {
                (view_b, size_b)
            };
            let dst_slot = AtlasSlot {
                x0: 1,
                y0: 1,
                width: cur_slot.width,
                height: cur_slot.height,
            };
            let rad = (eff_sx * 3.0).ceil().clamp(1.0, 48.0) as i32;
            self.encode_single_blur_pass(
                recorder,
                cur_view,
                cur_slot,
                dst_view,
                dst_size,
                dst_slot,
                (1.0, 0.0),
                eff_sx,
                rad,
            );
            cur_view = dst_view;
            cur_slot = dst_slot;
            ping_is_a = !ping_is_a;
        }
        if eff_sy > 0.05 {
            // 仅当水平 Pass 已将输入切离 `layer_view` 且无金字塔升采样时才直接写回 `layer_view`，
            // 严禁 `cur_view == layer_view`（仅垂直模糊）时把同一纹理同时绑为采样源与清屏颜色附件。
            let (dst_view, dst_size) = if levels == 0 && cur_view != layer_view {
                (layer_view, layer_tex_size)
            } else if ping_is_a {
                (view_a, size_a)
            } else {
                (view_b, size_b)
            };
            let dst_slot = AtlasSlot {
                x0: 1,
                y0: 1,
                width: cur_slot.width,
                height: cur_slot.height,
            };
            let rad = (eff_sy * 3.0).ceil().clamp(1.0, 48.0) as i32;
            self.encode_single_blur_pass(
                recorder,
                cur_view,
                cur_slot,
                dst_view,
                dst_size,
                dst_slot,
                (0.0, 1.0),
                eff_sy,
                rad,
            );
            cur_view = dst_view;
            cur_slot = dst_slot;
            ping_is_a = !ping_is_a;
        }

        // 3. 逐级双线性升采样回到原始分辨率并落盘至 `layer_view`。
        if levels > 0 {
            for (idx, &(uw, uh)) in level_dims.iter().rev().enumerate() {
                let is_last = idx + 1 == level_dims.len();
                let (dst_view, dst_size) = if is_last {
                    (layer_view, layer_tex_size)
                } else if ping_is_a {
                    (view_a, size_a)
                } else {
                    (view_b, size_b)
                };
                let dst_slot = AtlasSlot {
                    x0: 1,
                    y0: 1,
                    width: uw,
                    height: uh,
                };
                self.encode_single_scale_pass(
                    recorder, cur_view, cur_slot, dst_view, dst_size, dst_slot, false,
                );
                cur_view = dst_view;
                cur_slot = dst_slot;
                ping_is_a = !ping_is_a;
            }
        } else if cur_view != layer_view {
            // 仅执行了水平模糊（`eff_sy == 0`）：将结果拷贝回 `layer_view`。
            let dst_slot = AtlasSlot {
                x0: 1,
                y0: 1,
                width: content_w,
                height: content_h,
            };
            self.encode_single_scale_pass(
                recorder,
                cur_view,
                cur_slot,
                layer_view,
                layer_tex_size,
                dst_slot,
                false,
            );
        }
    }

    #[cfg(not(any(feature = "effects", feature = "shadows")))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode_gaussian_blur_in_place(
        &mut self,
        _recorder: &mut impl CommandRecorder,
        _layer_view: TextureViewId,
        _layer_tex_size: (u32, u32),
        _content_w: u32,
        _content_h: u32,
        _sigma_x: f32,
        _sigma_y: f32,
    ) {
    }

    #[cfg(any(feature = "effects", feature = "shadows"))]
    #[allow(clippy::too_many_arguments)]
    fn encode_single_blur_pass(
        &mut self,
        recorder: &mut impl CommandRecorder,
        src_view: TextureViewId,
        src_slot: AtlasSlot,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        dst_slot: AtlasSlot,
        dir: (f32, f32),
        sigma: f32,
        radius: i32,
    ) {
        let off = self.blur_staging.push_blur(
            dst_slot,
            dst_size,
            src_slot,
            dir,
            sigma,
            radius,
            EdgeMode::Transparent,
        );
        let tex_bg = self.create_blur_tex_bg(src_view);
        let att = ColorAttachment {
            view: dst_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui iso blur 1d pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        recorder.set_pipeline(self.blur_pipeline.expect("blur pipeline ready"));
        recorder.set_bind_slots(0, self.blur_ubo_bg.expect("blur ubo bg ready"), &[off]);
        recorder.set_bind_slots(1, tex_bg, &[]);
        recorder.draw(0..4, 0..1);
        recorder.end_render_pass();
    }

    #[cfg(any(feature = "effects", feature = "shadows"))]
    #[allow(clippy::too_many_arguments)]
    fn encode_single_scale_pass(
        &mut self,
        recorder: &mut impl CommandRecorder,
        src_view: TextureViewId,
        src_slot: AtlasSlot,
        dst_view: TextureViewId,
        dst_size: (u32, u32),
        dst_slot: AtlasSlot,
        downsample_box: bool,
    ) {
        let off = self.blur_staging.push_scale(
            dst_slot,
            dst_size,
            src_slot,
            EdgeMode::Transparent,
            downsample_box,
        );
        let tex_bg = self.create_blur_tex_bg(src_view);
        let att = ColorAttachment {
            view: dst_view,
            load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
            store_op: StoreOp::Store,
        };
        recorder.begin_render_pass(&RenderPassDescriptor {
            label: Some("zenui iso scale pass"),
            color_attachments: &[att],
            depth_stencil_attachment: None,
            opacity_class: TargetOpacityClass::AlphaBearing,
        });
        recorder.set_pipeline(self.scale_pipeline.expect("scale pipeline ready"));
        recorder.set_bind_slots(0, self.scale_ubo_bg.expect("scale ubo bg ready"), &[off]);
        recorder.set_bind_slots(1, tex_bg, &[]);
        recorder.draw(0..4, 0..1);
        recorder.end_render_pass();
    }

    #[cfg(any(feature = "effects", feature = "shadows"))]
    fn create_blur_tex_bg(&mut self, src_view: TextureViewId) -> BindGroupId {
        let bg = self
            .device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui iso blur src tex bg"),
                layout: self.blur_tex_bgl.expect("blur tex bgl ready"),
                entries: &[BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::TextureView(src_view),
                }],
            })
            .expect("iso blur tex bg");
        self.ephemeral_bgs.push(bg);
        bg
    }
}
