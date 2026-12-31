//! 共享视口 Uniform ABI 与嵌套 `R8Unorm` 裁剪掩码栈/货架图集池（`#![forbid(unsafe_code)]`）。
//!
//! - 所有 Tier-0（`quad`/`shadow`/`sprite`/`lcd_text`/`image`/`layer_blit`）与 Tier-1
//!   （内联 `SparseStrips`）管线共享同一 96 B [`VIEWPORT_UNIFORM_SIZE`] `@group(0)` 布局
//!   （动态偏移 UBO + `t_clip_mask` `R8Unorm` 非过滤纹理，经 `textureLoad` 采样，零采样器槽位占用）；
//! - [`ClipMaskPool`] 维护按需分配的 `R8Unorm` 裁剪掩码货架图集（每槽四周带 1px 零值保护环），
//!   将经 CPU 裁剪栈精确求交后的稀疏带单遍光栅化至各裁剪槽位，供 `clip-path`、`::selection`
//!   `EvenOdd` 挖空、彩色字形精灵与隔离图层裁剪掩码安全只读采样。

use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BlendMode, BufferDescriptor, BufferId, BufferUsages, ClearColor,
    ColorAttachment, ColorTargetState, ColorWrites, CommandRecorder, Extent3d, LoadOp, Origin3d,
    PrimitiveTopology, RectU32, RenderDevice, RenderPassDescriptor, RenderPipelineDescriptor,
    RenderPipelineId, ShaderModuleDescriptor, ShaderSourcePayload, ShaderStageFlags,
    StaticBindLayoutDescriptor, StaticBindSlotEntry, StoreOp, TargetOpacityClass,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId, TransientResourceRole, VertexAttribute,
    VertexBufferLayout, VertexFormat, VertexStepMode,
};

use super::PlatformDevice;
use super::aot_shaders;

/// 共享 `ViewportUniform` 结构体字节大小（6 × `vec4` = 96 B，含条件 Early-Z 深度槽位）。
pub(super) const VIEWPORT_UNIFORM_SIZE: u64 = 96;
/// `sdf_common.wgsl` 运行时积分步数上限（防止 FXC 静态展开循环）。
pub(super) const INTEGRAL_CAP_STEPS: u32 = 16;

const CLIP_MASK_UBO_SIZE: u64 = 32;
const CLIP_ATLAS_BUCKET_PX: u32 = 256;
const IDLE_RECLAIM_FRAMES: u32 = 60;

/// 与 `sparse_strips::GPU_STRIP_STRIDE` 同源的 24 字节紧凑 `GpuStrip` 实例属性。
pub(super) const GPU_STRIP_STRIDE: u64 = 24;
pub(super) const GPU_STRIP_ATTRS: [VertexAttribute; 2] = [
    VertexAttribute {
        format: VertexFormat::Uint32x4,
        offset: 0,
        shader_location: 0,
    },
    VertexAttribute {
        format: VertexFormat::Uint32x2,
        offset: 16,
        shader_location: 1,
    },
];

/// 供 `sdf_common.wgsl::active_clip_mask_coverage` 消费的激活裁剪掩码参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ViewportClipParams {
    /// 目标坐标系中的有效裁剪屏幕矩形 `[cx0, cy0, cx1, cy1]`。
    pub(super) screen_rect: [f32; 4],
    /// 从目标坐标映射到 `t_clip_mask` 纹素坐标的平移量 `[atlas_x - cx0, atlas_y - cy0]`。
    pub(super) slot_offset: [f32; 2],
}

/// 打包共享 96 字节 `ViewportUniform`（默认 `depth_z = 0.0`；`params.w` bit 0 编码 `Rgba16Float` 线性工作空间标志）。
pub(super) fn pack_viewport_uniform_full(
    tw: u32,
    th: u32,
    clear_rgba: [u8; 4],
    layer_origin: [f32; 2],
    lut_tex_width_bits: u32,
    clip: Option<ViewportClipParams>,
    format: TextureFormat,
) -> [u8; VIEWPORT_UNIFORM_SIZE as usize] {
    pack_viewport_uniform_with_depth(
        tw,
        th,
        clear_rgba,
        layer_origin,
        lut_tex_width_bits,
        clip,
        format,
        0.0,
    )
}

/// 打包带显式深度 `depth_z` 的 96 字节 `ViewportUniform`（供条件 Early-Z Pass 2 动态深度秩槽位使用）。
#[allow(clippy::too_many_arguments)]
pub(super) fn pack_viewport_uniform_with_depth(
    tw: u32,
    th: u32,
    clear_rgba: [u8; 4],
    layer_origin: [f32; 2],
    lut_tex_width_bits: u32,
    clip: Option<ViewportClipParams>,
    format: TextureFormat,
    depth_z: f32,
) -> [u8; VIEWPORT_UNIFORM_SIZE as usize] {
    let tw = tw.max(1);
    let th = th.max(1);
    let is_linear_fp16 = format == TextureFormat::Rgba16Float;
    let mut out = [0_u8; VIEWPORT_UNIFORM_SIZE as usize];
    let scale_size = [2.0 / tw as f32, 2.0 / th as f32, tw as f32, th as f32];
    for (i, v) in scale_size.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let clip_enabled = u32::from(clip.is_some());
    let flags = u32::from(is_linear_fp16);
    out[16..20].copy_from_slice(&INTEGRAL_CAP_STEPS.to_le_bytes());
    out[20..24].copy_from_slice(&clip_enabled.to_le_bytes());
    out[24..28].copy_from_slice(&lut_tex_width_bits.to_le_bytes());
    out[28..32].copy_from_slice(&flags.to_le_bytes());

    let c = super::sdf_pipeline::rgba_to_target_f32(clear_rgba, is_linear_fp16);
    let clear_pm = [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
    for (i, v) in clear_pm.iter().enumerate() {
        out[32 + i * 4..32 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    let (clip_off, clip_rect) = match clip {
        Some(c) => (c.slot_offset, c.screen_rect),
        None => ([0.0, 0.0], [0.0; 4]),
    };
    let orig_clip = [layer_origin[0], layer_origin[1], clip_off[0], clip_off[1]];
    for (i, v) in orig_clip.iter().enumerate() {
        out[48 + i * 4..48 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    for (i, v) in clip_rect.iter().enumerate() {
        out[64 + i * 4..64 + (i + 1) * 4].copy_from_slice(&v.to_le_bytes());
    }
    out[80..84].copy_from_slice(&depth_z.to_le_bytes());
    out
}

/// 创建 Tier-0 与 Tier-1 共享的 `@group(0)` 布局（96 B 动态偏移 UBO + 非过滤 `R8Unorm` 裁剪掩码纹理 + 只读 `ClipChain` 存储缓冲）。
pub(super) fn create_viewport_bgl(device: &impl RenderDevice) -> BindSlotLayoutId {
    device
        .create_bind_slot_layout(&StaticBindLayoutDescriptor {
            label: Some("zenui sdf viewport + clip mask bgl"),
            entries: &[
                StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
                        min_size: VIEWPORT_UNIFORM_SIZE,
                    },
                },
                StaticBindSlotEntry {
                    binding: 1,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::Texture2d { filterable: false },
                },
                StaticBindSlotEntry {
                    binding: 2,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer {
                        min_size: super::clip_chain::CLIP_CHAIN_NODE_STRIDE,
                    },
                },
            ],
        })
        .expect("viewport + clip mask bgl")
}

/// 常驻 `1×1 R8Unorm` 白色哑掩码（覆盖率 `1.0`），供未启用 `R8Unorm` 裁剪掩码的通道零成本绑定。
pub(super) struct DummyWhiteMask {
    device: PlatformDevice,
    texture: TextureId,
    view: TextureViewId,
}

impl Drop for DummyWhiteMask {
    fn drop(&mut self) {
        self.device.destroy_texture_view(self.view);
        self.device.destroy_texture(self.texture);
    }
}

impl DummyWhiteMask {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        let texture = device
            .create_texture(&TextureDescriptor::d2(
                Some("zenui dummy white r8 mask"),
                1,
                1,
                TextureFormat::R8Unorm,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ))
            .expect("dummy white r8 mask");
        device
            .write_texture_region(
                TextureCopyOrigin {
                    texture,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                &[255_u8],
                TextureDataLayout {
                    offset: 0,
                    bytes_per_row: 1,
                    rows_per_image: Some(1),
                },
                Extent3d::d2(1, 1),
            )
            .expect("dummy white mask upload");
        let view = device
            .create_texture_view(texture, &TextureViewDescriptor::default())
            .expect("dummy white mask view");
        Self {
            device: device.clone(),
            texture,
            view,
        }
    }

    #[inline]
    pub(super) const fn view(&self) -> TextureViewId {
        self.view
    }
}

/// 单个已分配的 `R8Unorm` 裁剪掩码槽位（精确物理像素 ROI，含图集坐标与 1-based 存储缓冲索引）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ClipMaskSlot {
    /// `1..=65535` 对应 `ss_clip_slots` 中的 1-based 槽位下标（`0` 保留表示无裁剪掩码）。
    pub(crate) slot_id: u16,
    /// 掩码在场景物理坐标系中的左上角 X。
    pub(crate) screen_x: u16,
    /// 掩码在场景物理坐标系中的左上角 Y。
    pub(crate) screen_y: u16,
    /// 掩码物理宽度。
    pub(crate) width: u16,
    /// 掩码物理高度。
    pub(crate) height: u16,
    /// 所在多页 `R8Unorm` 裁剪图集的 0-based 页索引。
    pub(crate) page: u16,
    /// 掩码内容在 `clip_atlas` 中的左上角 X（已避开 1px 零值保护环）。
    pub(crate) atlas_x: u16,
    /// 掩码内容在 `clip_atlas` 中的左上角 Y（已避开 1px 零值保护环）。
    pub(crate) atlas_y: u16,
}

impl ClipMaskSlot {
    /// 转换为 Tier-0 `ViewportUniform` 裁剪掩码参数（相对于目标图层原点 `target_origin`）。
    #[inline]
    pub(super) fn to_viewport_clip_params(self, target_origin: [f32; 2]) -> ViewportClipParams {
        let sx = f32::from(self.screen_x) - target_origin[0];
        let sy = f32::from(self.screen_y) - target_origin[1];
        ViewportClipParams {
            screen_rect: [
                sx,
                sy,
                sx + f32::from(self.width),
                sy + f32::from(self.height),
            ],
            slot_offset: [f32::from(self.atlas_x) - sx, f32::from(self.atlas_y) - sy],
        }
    }

    /// 打包为 `sparse_strips.wgsl` `ss_clip_slots` 所需的 2 个 `vec4<f32>`（场景物理坐标基准）。
    #[inline]
    pub(super) fn pack_storage_words(self) -> [[f32; 4]; 2] {
        let sx = f32::from(self.screen_x);
        let sy = f32::from(self.screen_y);
        let ax = f32::from(self.atlas_x);
        let ay = f32::from(self.atlas_y);
        [
            [sx, sy, ax - sx, ay - sy],
            [f32::from(self.width), f32::from(self.height), 0.0, 0.0],
        ]
    }
}

#[derive(Clone, Copy, Debug)]
struct ClipShelf {
    y: u32,
    height: u32,
    cursor_x: u32,
}

#[derive(Default)]
struct ClipAtlasPageShelf {
    shelves: Vec<ClipShelf>,
    next_y: u32,
    used_w: u32,
    used_h: u32,
}

impl ClipAtlasPageShelf {
    fn try_alloc(&mut self, alloc_w: u32, alloc_h: u32, cap_dim: u32) -> Option<(u32, u32)> {
        let mut best_idx: Option<usize> = None;
        let mut best_waste = u32::MAX;
        for (i, shelf) in self.shelves.iter().enumerate() {
            if alloc_h <= shelf.height
                && shelf.height <= alloc_h.saturating_mul(2).max(alloc_h + 16)
                && shelf.cursor_x.saturating_add(alloc_w) <= cap_dim
            {
                let waste = shelf.height - alloc_h;
                if waste < best_waste {
                    best_waste = waste;
                    best_idx = Some(i);
                    if waste == 0 {
                        break;
                    }
                }
            }
        }
        let (sx, sy) = if let Some(i) = best_idx {
            let shelf = &mut self.shelves[i];
            let x = shelf.cursor_x;
            let y = shelf.y;
            shelf.cursor_x += alloc_w;
            (x, y)
        } else {
            if self.next_y.saturating_add(alloc_h) > cap_dim {
                return None;
            }
            let y = self.next_y;
            self.next_y += alloc_h;
            self.shelves.push(ClipShelf {
                y,
                height: alloc_h,
                cursor_x: alloc_w,
            });
            (0, y)
        };
        self.used_w = self.used_w.max(sx + alloc_w);
        self.used_h = self.used_h.max(sy + alloc_h);
        Some((sx, sy))
    }
}

/// CPU 侧帧内多页 `R8Unorm` 裁剪掩码货架规划器（零 GPU 依赖，单页满时自动扩页，不因 4096 静态上限误丢图层）。
#[derive(Default)]
pub(crate) struct ClipMaskShelfPlanner {
    pages: Vec<ClipAtlasPageShelf>,
    slots: Vec<ClipMaskSlot>,
}

impl ClipMaskShelfPlanner {
    pub(crate) fn clear(&mut self) {
        self.pages.clear();
        self.slots.clear();
    }

    /// 为场景物理矩形 `(screen_x, screen_y, width, height)` 分配含 1px 零值保护环的图集槽位（按需自动开新页）。
    pub(crate) fn alloc_slot(
        &mut self,
        screen_x: u16,
        screen_y: u16,
        width: u16,
        height: u16,
        max_dim: u32,
    ) -> Option<ClipMaskSlot> {
        if width == 0 || height == 0 || self.slots.len() >= usize::from(u16::MAX) {
            return None;
        }
        let cap_dim = max_dim.clamp(256, u32::from(u16::MAX));
        let alloc_w = u32::from(width).checked_add(2)?;
        let alloc_h = u32::from(height).checked_add(2)?;
        if alloc_w > cap_dim || alloc_h > cap_dim {
            return None;
        }

        let mut chosen: Option<(u16, u32, u32)> = None;
        for (page_idx, page) in self.pages.iter_mut().enumerate() {
            if let Some((sx, sy)) = page.try_alloc(alloc_w, alloc_h, cap_dim) {
                chosen = Some((page_idx as u16, sx, sy));
                break;
            }
        }
        let (page, sx, sy) = match chosen {
            Some(c) => c,
            None => {
                if self.pages.len() >= usize::from(u16::MAX) {
                    return None;
                }
                let page_idx = self.pages.len() as u16;
                let mut new_page = ClipAtlasPageShelf::default();
                let (sx, sy) = new_page.try_alloc(alloc_w, alloc_h, cap_dim)?;
                self.pages.push(new_page);
                (page_idx, sx, sy)
            }
        };

        let slot = ClipMaskSlot {
            slot_id: (self.slots.len() as u16) + 1,
            screen_x,
            screen_y,
            width,
            height,
            page,
            atlas_x: (sx + 1) as u16,
            atlas_y: (sy + 1) as u16,
        };
        self.slots.push(slot);
        Some(slot)
    }

    pub(crate) fn slots(&self) -> &[ClipMaskSlot] {
        &self.slots
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub(crate) fn page_atlas_sizes(&self, max_dim: u32) -> Vec<(u32, u32)> {
        let cap = max_dim.clamp(256, u32::from(u16::MAX));
        let bucket = |v: u32| {
            v.max(1)
                .next_multiple_of(CLIP_ATLAS_BUCKET_PX)
                .min(cap)
                .max(v)
        };
        self.pages
            .iter()
            .map(|p| (bucket(p.used_w), bucket(p.used_h)))
            .collect()
    }
}

struct PooledR8Texture {
    device: PlatformDevice,
    texture: TextureId,
    view: TextureViewId,
    width: u32,
    height: u32,
}

impl Drop for PooledR8Texture {
    fn drop(&mut self) {
        self.device
            .release_transient_texture(self.texture, self.view);
    }
}

impl PooledR8Texture {
    fn create(device: &PlatformDevice, w: u32, h: u32, label: &str) -> Self {
        let width = w.max(1);
        let height = h.max(1);
        let (texture, view) = device
            .acquire_transient_texture(
                TransientResourceRole::MaskScratch,
                &TextureDescriptor::d2(
                    Some(label),
                    width,
                    height,
                    TextureFormat::R8Unorm,
                    TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_SRC,
                ),
            )
            .expect("pooled r8 clip mask texture");
        Self {
            device: device.clone(),
            texture,
            view,
            width,
            height,
        }
    }

    fn matches_at_least(&self, min_w: u32, min_h: u32) -> bool {
        self.width >= min_w
            && self.height >= min_h
            && self.width <= min_w.saturating_mul(2).max(256)
            && self.height <= min_h.saturating_mul(2).max(256)
    }
}

/// 单条待光栅化至 `R8Unorm` 裁剪掩码槽位的条带范围描述。
#[derive(Clone, Copy, Debug)]
pub(super) struct PendingClipSlotDraw {
    pub(super) slot: ClipMaskSlot,
    pub(super) strip_start: u32,
    pub(super) strip_end: u32,
}

/// GPU 侧 `R8Unorm` 裁剪掩码货架图集池与光栅化管线（严格子先父后析构，单提交多次分派安全）。
pub(super) struct ClipMaskPool {
    device: PlatformDevice,
    ubo_bgl: BindSlotLayoutId,
    res_bgl: BindSlotLayoutId,
    pipeline: RenderPipelineId,
    dummy_white: DummyWhiteMask,
    ubo_buffer: Option<BufferId>,
    ubo_capacity: u64,
    ubo_bg: Option<BindGroupId>,
    ubo_align: u64,
    ubo_staging: Vec<u8>,
    retired_ubo_chunks: Vec<(BufferId, BindGroupId)>,
    ephemeral_bgs: Vec<BindGroupId>,
    pages: Vec<PooledR8Texture>,
    retired_pages: Vec<PooledR8Texture>,
    idle_frames: u32,
}

impl Drop for ClipMaskPool {
    fn drop(&mut self) {
        self.clear_ephemeral_bgs();
        self.device.destroy_render_pipeline(self.pipeline);
        if let Some(bg) = self.ubo_bg.take() {
            self.device.destroy_bind_group(bg);
        }
        if let Some(buf) = self.ubo_buffer.take() {
            self.device.destroy_buffer(buf);
        }
        self.pages.clear();
        self.retired_pages.clear();
        self.device.destroy_bind_slot_layout(self.ubo_bgl);
        self.device.destroy_bind_slot_layout(self.res_bgl);
    }
}

impl ClipMaskPool {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        let ubo_align = u64::from(
            device
                .capabilities()
                .min_uniform_buffer_offset_alignment
                .max(256),
        );
        let ubo_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui clip mask ubo bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::VERTEX_FRAGMENT,
                    kind: BindingSlotKind::UniformBuffer {
                        dynamic_offset: true,
                        min_size: CLIP_MASK_UBO_SIZE,
                    },
                }],
            })
            .expect("clip mask ubo bgl");
        let res_bgl = device
            .create_bind_slot_layout(&StaticBindLayoutDescriptor {
                label: Some("zenui clip mask res bgl"),
                entries: &[StaticBindSlotEntry {
                    binding: 0,
                    visibility: ShaderStageFlags::FRAGMENT,
                    kind: BindingSlotKind::ReadOnlyStorageBuffer { min_size: 4 },
                }],
            })
            .expect("clip mask res bgl");
        let pipeline = device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("zenui r8 clip mask pipeline"),
                bind_slot_layouts: &[ubo_bgl, res_bgl],
                root_constants_bytes: 0,
                shader: ShaderModuleDescriptor {
                    label: Some("zenui r8 clip mask shader"),
                    source: ShaderSourcePayload::Aot(aot_shaders::CLIP_MASK.payload()),
                    vertex_entry: Some("vs_clip_strip"),
                    fragment_entry: Some("fs_clip_strip"),
                    compute_entry: None,
                    sha256: Some(aot_shaders::CLIP_MASK.artifact_sha256),
                },
                vertex_buffers: &[VertexBufferLayout {
                    array_stride: GPU_STRIP_STRIDE,
                    step_mode: VertexStepMode::Instance,
                    attributes: &GPU_STRIP_ATTRS,
                }],
                topology: PrimitiveTopology::TriangleStrip,
                color_targets: &[ColorTargetState {
                    format: TextureFormat::R8Unorm,
                    blend: BlendMode::Replace,
                    write_mask: ColorWrites::RED,
                }],
                depth_stencil: None,
            })
            .expect("r8 clip mask pipeline");

        Self {
            device: device.clone(),
            ubo_bgl,
            res_bgl,
            pipeline,
            dummy_white: DummyWhiteMask::new(device),
            ubo_buffer: None,
            ubo_capacity: 0,
            ubo_bg: None,
            ubo_align,
            ubo_staging: Vec::with_capacity(1024),
            retired_ubo_chunks: Vec::new(),
            ephemeral_bgs: Vec::new(),
            pages: Vec::new(),
            retired_pages: Vec::new(),
            idle_frames: 0,
        }
    }

    pub(super) fn clear_ephemeral_bgs(&mut self) {
        for bg in self.ephemeral_bgs.drain(..) {
            self.device.destroy_bind_group(bg);
        }
        for (buf, bg) in self.retired_ubo_chunks.drain(..) {
            self.device.destroy_bind_group(bg);
            self.device.destroy_buffer(buf);
        }
        self.retired_pages.clear();
    }

    /// 帧初复位单调 UBO 暂存并释放上帧临时绑定组与退役块/页（每帧严格调用一次）。
    pub(super) fn begin_frame(&mut self) {
        self.clear_ephemeral_bgs();
        self.ubo_staging.clear();
    }

    #[inline]
    pub(super) const fn dummy_white_view(&self) -> TextureViewId {
        self.dummy_white.view()
    }

    pub(super) fn note_idle_frame(&mut self) {
        self.begin_frame();
        if !self.pages.is_empty() {
            self.idle_frames = self.idle_frames.saturating_add(1);
            if self.idle_frames >= IDLE_RECLAIM_FRAMES {
                self.pages.clear();
                self.idle_frames = 0;
            }
        }
    }

    fn ensure_ubo_headroom(&mut self, add_draws: usize) -> BindGroupId {
        let cur = (self.ubo_staging.len() as u64).next_multiple_of(self.ubo_align);
        let add_bytes = ((add_draws as u64) * self.ubo_align).max(self.ubo_align);
        let required = cur.saturating_add(add_bytes);
        if required > self.ubo_capacity || self.ubo_buffer.is_none() {
            if let (Some(old_buf), Some(old_bg)) = (self.ubo_buffer.take(), self.ubo_bg.take()) {
                self.retired_ubo_chunks.push((old_buf, old_bg));
            }
            let new_cap = add_bytes
                .max(self.ubo_capacity.saturating_mul(2))
                .next_power_of_two()
                .max(self.ubo_align.max(CLIP_MASK_UBO_SIZE));
            let buf = self
                .device
                .create_buffer(&BufferDescriptor {
                    label: Some("zenui clip mask dynamic ubo"),
                    size: new_cap,
                    usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                })
                .expect("clip mask ubo");
            let bg = self
                .device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui clip mask ubo bg"),
                    layout: self.ubo_bgl,
                    entries: &[BindSlotEntry {
                        binding: 0,
                        resource: BindSlotResource::Buffer {
                            buffer: buf,
                            offset: 0,
                            size: Some(CLIP_MASK_UBO_SIZE),
                        },
                    }],
                })
                .expect("clip mask ubo bg");
            self.ubo_buffer = Some(buf);
            self.ubo_bg = Some(bg);
            self.ubo_capacity = new_cap;
            self.ubo_staging.clear();
        }
        self.ubo_bg.expect("ubo bg ready")
    }

    fn push_ubo_entry(&mut self, dst_size: (u32, u32), dst_offset: [f32; 2]) -> u32 {
        let cur = self.ubo_staging.len() as u64;
        let aligned = cur.next_multiple_of(self.ubo_align);
        self.ubo_staging.resize(aligned as usize, 0);
        let dw = dst_size.0.max(1) as f32;
        let dh = dst_size.1.max(1) as f32;
        for f in [
            2.0 / dw,
            2.0 / dh,
            dw,
            dh,
            dst_offset[0],
            dst_offset[1],
            0.0,
            0.0,
        ] {
            self.ubo_staging.extend_from_slice(&f.to_le_bytes());
        }
        aligned as u32
    }

    /// 将单次分派全部货架打包的裁剪掩码槽位按页光栅化进多页 `R8Unorm` 裁剪图集，返回各页视图 ID。
    ///
    /// 每个槽位绘制前均设置精确硬件裁剪矩形 `RectU32(atlas_x, atlas_y, width, height)`，杜绝 4×4
    /// 瓦片对齐条带在非 4 倍数视口/槽位边界溢出覆写 1px 保护环或相邻槽位内容；同帧多次分派单调追加
    /// UBO 切片并在页扩容时延迟退役旧页，确保单命令提交内零资源覆写。
    pub(super) fn encode_atlas_pages(
        &mut self,
        recorder: &mut impl CommandRecorder,
        page_sizes: &[(u32, u32)],
        strip_vb: BufferId,
        alphas_sb: BufferId,
        draws: &[PendingClipSlotDraw],
    ) -> Vec<TextureViewId> {
        if draws.is_empty() || page_sizes.is_empty() {
            return Vec::new();
        }
        self.idle_frames = 0;

        let mut views = Vec::with_capacity(page_sizes.len());
        let mut actual_sizes = Vec::with_capacity(page_sizes.len());
        for (idx, &(req_w, req_h)) in page_sizes.iter().enumerate() {
            if idx >= self.pages.len() {
                self.pages.push(PooledR8Texture::create(
                    &self.device,
                    req_w,
                    req_h,
                    "zenui r8 clip mask atlas",
                ));
            } else if !self.pages[idx].matches_at_least(req_w, req_h) {
                let old = std::mem::replace(
                    &mut self.pages[idx],
                    PooledR8Texture::create(&self.device, req_w, req_h, "zenui r8 clip mask atlas"),
                );
                self.retired_pages.push(old);
            }
            let p = &self.pages[idx];
            views.push(p.view);
            actual_sizes.push((p.width, p.height));
        }

        // 先确保单调 UBO 具备本批连续空间，再仅将本批追加切片上传至对应偏移，绝不覆写同帧前序分派的 UBO 数据。
        let ubo_bg = self.ensure_ubo_headroom(draws.len());
        let aligned_start = (self.ubo_staging.len() as u64).next_multiple_of(self.ubo_align);
        self.ubo_staging.resize(aligned_start as usize, 0);
        let write_start = self.ubo_staging.len();
        let mut offsets = Vec::with_capacity(draws.len());
        for d in draws {
            let p_idx = usize::from(d.slot.page);
            let atlas_size = actual_sizes.get(p_idx).copied().unwrap_or((1, 1));
            let off_x = f32::from(d.slot.atlas_x) - f32::from(d.slot.screen_x);
            let off_y = f32::from(d.slot.atlas_y) - f32::from(d.slot.screen_y);
            let off = self.push_ubo_entry(atlas_size, [off_x, off_y]);
            offsets.push(off);
        }
        let slice = &self.ubo_staging[write_start..];
        if !slice.is_empty() {
            self.device
                .write_buffer(
                    self.ubo_buffer.expect("ubo ready"),
                    write_start as u64,
                    slice,
                )
                .expect("clip mask ubo slice upload");
        }

        let res_bg = self
            .device
            .create_bind_group(&BindGroupDescriptor {
                label: Some("zenui clip mask atlas res bg"),
                layout: self.res_bgl,
                entries: &[BindSlotEntry {
                    binding: 0,
                    resource: BindSlotResource::Buffer {
                        buffer: alphas_sb,
                        offset: 0,
                        size: None,
                    },
                }],
            })
            .expect("clip mask res bg");
        self.ephemeral_bgs.push(res_bg);

        for (page_idx, &atlas_view) in views.iter().enumerate() {
            let att = ColorAttachment {
                view: atlas_view,
                load_op: LoadOp::Clear(ClearColor::TRANSPARENT),
                store_op: StoreOp::Store,
            };
            recorder.begin_render_pass(&RenderPassDescriptor {
                label: Some("zenui r8 clip mask atlas pass"),
                color_attachments: &[att],
                depth_stencil_attachment: None,
                opacity_class: TargetOpacityClass::AlphaBearing,
            });
            recorder.set_pipeline(self.pipeline);
            recorder.set_bind_slots(1, res_bg, &[]);
            recorder.set_vertex_buffer(0, strip_vb, 0, None);
            for (d, ubo_off) in draws.iter().zip(offsets.iter().copied()) {
                if usize::from(d.slot.page) == page_idx
                    && d.strip_start < d.strip_end
                    && d.slot.width > 0
                    && d.slot.height > 0
                {
                    recorder.set_scissor_rect(RectU32::new(
                        u32::from(d.slot.atlas_x),
                        u32::from(d.slot.atlas_y),
                        u32::from(d.slot.width),
                        u32::from(d.slot.height),
                    ));
                    recorder.set_bind_slots(0, ubo_bg, &[ubo_off]);
                    recorder.draw(0..4, d.strip_start..d.strip_end);
                }
            }
            recorder.end_render_pass();
        }

        views
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_mask_shelf_planner_packs_distinct_slots_and_spills_to_multiple_pages() {
        let mut planner = ClipMaskShelfPlanner::default();
        let s1 = planner.alloc_slot(10, 20, 64, 48, 4096).expect("s1");
        let s2 = planner.alloc_slot(100, 30, 80, 48, 4096).expect("s2");
        assert_eq!(s1.slot_id, 1);
        assert_eq!(s2.slot_id, 2);
        assert_eq!(s1.page, 0);
        assert_eq!(s2.page, 0);
        assert_eq!(s1.atlas_x, 1);
        assert_eq!(s1.atlas_y, 1);
        assert!(
            s2.atlas_x >= s1.atlas_x + s1.width + 2,
            "adjacent clip slots must keep >=2px separation (1px guard ring each)"
        );
        let vp_clip = s1.to_viewport_clip_params([0.0, 0.0]);
        assert_eq!(vp_clip.screen_rect, [10.0, 20.0, 74.0, 68.0]);
        assert_eq!(vp_clip.slot_offset, [-9.0, -19.0]);
        let sizes = planner.page_atlas_sizes(4096);
        assert_eq!(sizes.len(), 1);
        assert!(sizes[0].0 >= 256 && sizes[0].1 >= 256);

        // 验证 4K 大槽位在单页满后自动分页，绝不返回 None 导致图层被静默丢弃。
        let mut p4k = ClipMaskShelfPlanner::default();
        let a = p4k.alloc_slot(0, 0, 3840, 2160, 4096).expect("4k slot 1");
        let b = p4k.alloc_slot(0, 0, 3840, 2160, 4096).expect("4k slot 2");
        assert_eq!(a.page, 0);
        assert_eq!(b.page, 1);
        assert_eq!(p4k.page_atlas_sizes(4096).len(), 2);
    }
}
