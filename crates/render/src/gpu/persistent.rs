//! S07 持久渲染纹理事务管理器（ADR-0078）。
//!
//! 为 damage-closed 局部编码提供单源事务状态机，供离屏差分门禁与真实 `WindowHost` 共用：
//! - 维护与表面同尺寸同格式的持久目标纹理（`RENDER_ATTACHMENT | COPY_SRC | COPY_DST`）；
//! - 跟踪单调递增的 `generation`、`valid` 有效位与 `uncommitted_dirty` 累积脏区；
//! - 仅在 GPU `queue.submit` 成功后清空 `uncommitted_dirty` 并标记有效；
//! - 在 `Timeout`/`Occluded` 跳过帧时保留未提交脏区供下一帧合并补齐；
//! - 在 resize、scale/format/palette 变更、设备丢失或 `present` 失败时立即递增 `generation`
//!   并标记 `valid = false`，强制下一帧执行完整重建。

use wgpu::{
    Device, Extent3d, Texture, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    TextureView, TextureViewDescriptor,
};

use crate::layout::geometry::Viewport;
use crate::scene::Damage;

use super::RenderPalette;

/// 持久目标纹理分配的步长桶（像素）：拖拽缩放落在同一 256px 桶内时零 GPU 纹理重建。
const ALLOC_BUCKET_PX: u32 = 256;

/// 将逻辑物理尺寸向上取整至 256px 步长桶，同时不超过设备 2D 纹理上限。
fn bucket_dim(dim: u16, max_dim: u32) -> u16 {
    let min_dim = u32::from(dim.max(1));
    let cap = max_dim.min(u32::from(u16::MAX)).max(min_dim);
    let rounded = min_dim.next_multiple_of(ALLOC_BUCKET_PX).min(cap);
    rounded.max(min_dim) as u16
}

/// 单窗口 / 单离屏目标的持久纹理与提交事务状态。
pub struct PersistentTarget {
    texture: Option<Texture>,
    view: Option<TextureView>,
    depth_view: Option<TextureView>,
    scratch_texture: Option<Texture>,
    scratch_view: Option<TextureView>,
    width: u16,
    height: u16,
    alloc_width: u16,
    alloc_height: u16,
    format: Option<TextureFormat>,
    scale_bits: u32,
    palette: Option<RenderPalette>,
    device_epoch: u64,
    generation: u64,
    valid: bool,
    uncommitted_dirty: Damage,
    last_committed_scene_id: Option<u64>,
    /// 连续未复用 `scratch_texture` 的全帧计数；达到阈值后自动释放闲置暂存纹理。
    frames_since_scratch_used: u32,
}

/// 连续超过该数量的全帧未触发局部编码时自动回收 `scratch_texture`（与 `FilterPipelines` 同周期）。
const SCRATCH_IDLE_RECLAIM_FRAMES: u32 = 60;

impl PersistentTarget {
    /// 创建初始无效的持久目标；首帧必然执行全帧构建。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            texture: None,
            view: None,
            depth_view: None,
            scratch_texture: None,
            scratch_view: None,
            width: 0,
            height: 0,
            alloc_width: 0,
            alloc_height: 0,
            format: None,
            scale_bits: 0,
            palette: None,
            device_epoch: 0,
            generation: 0,
            valid: false,
            uncommitted_dirty: Damage::none(),
            last_committed_scene_id: None,
            frames_since_scratch_used: 0,
        }
    }

    /// 持久纹理单调递增的事务代际号（每次失效/重建严格递增）。
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// 当前持久纹理是否持有完整且与最近成功提交一致的帧内容（允许局部编码）。
    pub const fn is_valid(&self) -> bool {
        self.valid && self.texture.is_some()
    }

    /// 是否已懒分配局部编码暂存纹理（纯 SDF 局部提交与全帧路径均保持 `false`）。
    pub const fn has_scratch_texture(&self) -> bool {
        self.scratch_texture.is_some()
    }

    /// 检查当前持久纹理是否有效且与给定物理尺寸、缩放比和调色板兼容（供 CPU 侧规划精确匹配 GPU 路径）。
    pub(crate) fn is_compatible_for_plan(
        &self,
        width: u16,
        height: u16,
        scale: f32,
        palette: RenderPalette,
    ) -> bool {
        self.is_valid()
            && self.width == width
            && self.height == height
            && self.scale_bits == scale.to_bits()
            && self.palette == Some(palette)
    }

    /// 上一次未提交成功的累积脏区是否为空。
    pub fn has_uncommitted_dirty(&self) -> bool {
        !self.uncommitted_dirty.is_empty()
    }

    /// 底层持久纹理引用（用于向 swapchain `surface_texture` 拷贝或测试读回）。
    pub fn texture(&self) -> Option<&Texture> {
        self.texture.as_ref()
    }

    /// 底层持久纹理视图引用。
    pub fn view(&self) -> Option<&TextureView> {
        self.view.as_ref()
    }

    /// 与底层持久纹理同分配尺寸的深度视图引用（按需懒分配，避免混合 SDF 帧白建 `Depth24Plus` 纹理）。
    pub(crate) fn ensure_depth_view(&mut self, device: &Device) -> &TextureView {
        if self.depth_view.is_none() {
            let view = device
                .create_texture(&TextureDescriptor {
                    label: Some("zenui persistent depth"),
                    size: Extent3d {
                        width: u32::from(self.alloc_width.max(1)),
                        height: u32::from(self.alloc_height.max(1)),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: TextureDimension::D2,
                    format: TextureFormat::Depth24Plus,
                    usage: TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&TextureViewDescriptor::default());
            self.depth_view = Some(view);
        }
        self.depth_view.as_ref().expect("depth view initialized")
    }

    /// 立即作废当前持久纹理状态（resize、scale/format/palette 变更、设备丢失或 `present` 失败时调用）。
    pub fn invalidate(&mut self) {
        self.valid = false;
        self.uncommitted_dirty = Damage::none();
        self.last_committed_scene_id = None;
        self.generation = self.generation.wrapping_add(1).max(1);
    }

    /// 释放 GPU 纹理对象并作废状态（设备丢失重建前调用）。
    pub fn drop_texture(&mut self) {
        self.texture = None;
        self.view = None;
        self.depth_view = None;
        self.scratch_texture = None;
        self.scratch_view = None;
        self.width = 0;
        self.height = 0;
        self.alloc_width = 0;
        self.alloc_height = 0;
        self.format = None;
        self.device_epoch = 0;
        self.frames_since_scratch_used = 0;
        self.invalidate();
    }

    /// 懒分配与持久纹理同分配桶尺寸同格式的局部编码暂存纹理（仅在首次触发局部编码时分配，全帧路径零显存开销）。
    ///
    /// 局部编码在暂存纹理上以硬件 `LoadOp::Clear` 与未截断的原始几何光栅化受影响条目，再按物理像素
    /// 精确矩形通过硬件 `copy_texture_to_texture` 回写持久纹理，彻底避免 `vello_gpu` `split_rect` 在
    /// 非整数缩放边界截断大矩形时产生的 1 LSB 浮点插值差异。
    pub(crate) fn ensure_scratch(&mut self, device: &Device) -> (&Texture, &TextureView) {
        self.frames_since_scratch_used = 0;
        if self.scratch_texture.is_none() {
            let format = self
                .format
                .expect("ensure_compatible called before ensure_scratch");
            let texture = device.create_texture(&TextureDescriptor {
                label: Some("zenui persistent partial scratch"),
                size: Extent3d {
                    width: u32::from(self.alloc_width.max(1)),
                    height: u32::from(self.alloc_height.max(1)),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::COPY_SRC
                    | TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor::default());
            self.scratch_texture = Some(texture);
            self.scratch_view = Some(view);
        }
        (
            self.scratch_texture.as_ref().expect("scratch initialized"),
            self.scratch_view
                .as_ref()
                .expect("scratch view initialized"),
        )
    }

    /// 获取 `(scratch_texture, persistent_texture)` 对，用于将局部编码结果精确拷回持久纹理。
    pub(crate) fn scratch_and_target(&self) -> Option<(&Texture, &Texture)> {
        Some((self.scratch_texture.as_ref()?, self.texture.as_ref()?))
    }

    /// 纯 SDF 零 `scratch` 局部提交帧通知本帧未触碰暂存纹理；连续 60 帧闲置后自动释放既有 `scratch_texture`。
    pub(crate) fn note_scratch_unused(&mut self) {
        if self.scratch_texture.is_some() {
            self.frames_since_scratch_used = self.frames_since_scratch_used.saturating_add(1);
            if self.frames_since_scratch_used >= SCRATCH_IDLE_RECLAIM_FRAMES {
                self.scratch_texture = None;
                self.scratch_view = None;
                self.frames_since_scratch_used = 0;
            }
        }
    }

    /// 确保底层持久纹理与当前 `(width, height, format, scale, palette)` 完全匹配；
    /// 任一维度变化都会递增 `generation` 并强制本帧走全帧重建。
    pub fn ensure_compatible(
        &mut self,
        device: &Device,
        width: u16,
        height: u16,
        format: TextureFormat,
        scale: f32,
        palette: RenderPalette,
    ) -> &TextureView {
        self.ensure_compatible_for_epoch(
            device,
            self.device_epoch,
            width,
            height,
            format,
            scale,
            palette,
        )
    }

    /// 结合渲染器设备代际 `device_epoch` 确保底层持久纹理与当前设备与参数完全匹配，
    /// 防止调用方跨重建后的 [`super::GpuRenderer`] 误复用旧设备纹理。
    ///
    /// 底层纹理与配套深度视图按 256px 桶尺寸分配；在桶内拖拽缩放时只作废逻辑内容并递增
    /// `generation`，零 GPU 纹理重建，显著降低实时缩放时的驱动同步卡顿。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_compatible_for_epoch(
        &mut self,
        device: &Device,
        device_epoch: u64,
        width: u16,
        height: u16,
        format: TextureFormat,
        scale: f32,
        palette: RenderPalette,
    ) -> &TextureView {
        let max_dim = device.limits().max_texture_dimension_2d;
        let need_grow = width > self.alloc_width || height > self.alloc_height;
        let need_shrink = (self.alloc_width > 512
            && u32::from(width.max(1)).saturating_mul(2) < u32::from(self.alloc_width))
            || (self.alloc_height > 512
                && u32::from(height.max(1)).saturating_mul(2) < u32::from(self.alloc_height));
        let need_realloc = self.texture.is_none()
            || self.device_epoch != device_epoch
            || self.format != Some(format)
            || need_grow
            || need_shrink;
        if need_realloc {
            let alloc_w = bucket_dim(width, max_dim);
            let alloc_h = bucket_dim(height, max_dim);
            let texture = device.create_texture(&TextureDescriptor {
                label: Some("zenui persistent render target"),
                size: Extent3d {
                    width: u32::from(alloc_w),
                    height: u32::from(alloc_h),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT
                    | TextureUsages::COPY_SRC
                    | TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let view = texture.create_view(&TextureViewDescriptor::default());
            self.texture = Some(texture);
            self.view = Some(view);
            self.depth_view = None;
            self.scratch_texture = None;
            self.scratch_view = None;
            self.width = width;
            self.height = height;
            self.alloc_width = alloc_w;
            self.alloc_height = alloc_h;
            self.format = Some(format);
            self.device_epoch = device_epoch;
            self.scale_bits = scale.to_bits();
            self.palette = Some(palette);
            self.invalidate();
        } else if self.width != width
            || self.height != height
            || self.scale_bits != scale.to_bits()
            || self.palette != Some(palette)
        {
            self.width = width;
            self.height = height;
            self.scale_bits = scale.to_bits();
            self.palette = Some(palette);
            self.invalidate();
        }
        self.view.as_ref().expect("persistent view initialized")
    }

    /// 计算本帧必须重绘的有效脏区：`frame_damage ∪ uncommitted_dirty`。
    pub fn effective_damage(&self, frame_damage: &Damage, viewport: Viewport) -> Damage {
        let mut combined = self.uncommitted_dirty.clone();
        combined.absorb(frame_damage, viewport);
        combined
    }

    /// 记录尚未提交到 GPU 的脏区（例如 `Timeout`/`Occluded` 或渲染失败前保留，避免丢脏）。
    pub fn note_uncommitted(&mut self, damage: &Damage, viewport: Viewport) {
        if !self.valid {
            return;
        }
        self.uncommitted_dirty.absorb(damage, viewport);
    }

    /// 在 `queue.submit` 成功后提交本帧事务：清空未提交脏区并确认持久纹理有效。
    pub fn commit_submitted(&mut self, scene_id: u64, was_full_frame: bool) {
        if was_full_frame || self.valid {
            self.valid = true;
            self.uncommitted_dirty = Damage::none();
            self.last_committed_scene_id = Some(scene_id);
        }
        if was_full_frame && self.scratch_texture.is_some() {
            self.frames_since_scratch_used = self.frames_since_scratch_used.saturating_add(1);
            if self.frames_since_scratch_used >= SCRATCH_IDLE_RECLAIM_FRAMES {
                self.scratch_texture = None;
                self.scratch_view = None;
                self.frames_since_scratch_used = 0;
            }
        }
    }

    /// 上次成功提交到持久纹理的场景序号。
    pub const fn last_committed_scene_id(&self) -> Option<u64> {
        self.last_committed_scene_id
    }
}

impl Default for PersistentTarget {
    fn default() -> Self {
        Self::new()
    }
}
