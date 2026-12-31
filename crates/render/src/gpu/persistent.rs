//! S07 持久渲染纹理事务管理器（ADR-0078）。
//!
//! 为 damage-closed 局部编码提供单源事务状态机，供离屏差分门禁与真实 `WindowHost` 共用：
//! - 维护与表面同尺寸同格式的持久目标纹理（`RENDER_ATTACHMENT | COPY_SRC | COPY_DST`），
//!   不参与瞬态 Placed-Heap 别名池；
//! - 跟踪单调递增的 `generation`、`valid` 有效位与 `uncommitted_dirty` 累积脏区；
//! - 记录最近一次在持久纹理内实际写入的物理像素矩形切片，供 `FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现复用；
//! - 仅在 GPU 命令提交成功后清空 `uncommitted_dirty` 并标记有效；
//! - 在 `Timeout`/`Occluded` 跳过帧时保留未提交脏区供下一帧合并补齐；
//! - 在 resize、scale/format/palette 变更、设备丢失或 `present` 失败时立即递增 `generation`
//!   并标记 `valid = false`，强制下一帧执行完整重建。

use zenui_gpu::{
    RectU32, RenderDevice, SubpixelLayout, TextureDescriptor as GpuTextureDescriptor,
    TextureFormat as GpuTextureFormat, TextureId, TextureUsages as GpuTextureUsages,
    TextureViewDescriptor as GpuTextureViewDescriptor, TextureViewId,
};

use crate::layout::geometry::Viewport;
use crate::scene::Damage;

use super::{PlatformDevice, RenderPalette};

/// 持久目标纹理分配的步长桶（像素）：拖拽缩放落在同一 256px 桶内时零 GPU 纹理重建。
const ALLOC_BUCKET_PX: u32 = 256;

/// 将逻辑物理尺寸向上取整至 256px 步长桶，同时不超过设备 2D 纹理上限。
fn bucket_dim(dim: u16, max_dim: u32) -> u16 {
    let min_dim = u32::from(dim.max(1));
    let cap = max_dim.min(u32::from(u16::MAX)).max(min_dim);
    let rounded = min_dim.next_multiple_of(ALLOC_BUCKET_PX).min(cap);
    rounded.max(min_dim) as u16
}

struct OwnedGpuTexture {
    device: PlatformDevice,
    id: TextureId,
    view_id: TextureViewId,
}

impl OwnedGpuTexture {
    fn create(
        device: &PlatformDevice,
        label: &str,
        width: u32,
        height: u32,
        format: GpuTextureFormat,
        usage: GpuTextureUsages,
    ) -> Self {
        let id = device
            .create_texture(&GpuTextureDescriptor::d2(
                Some(label),
                width,
                height,
                format,
                usage,
            ))
            .expect("persistent texture");
        let view_id = device
            .create_texture_view(id, &GpuTextureViewDescriptor::default())
            .expect("persistent texture view");
        Self {
            device: device.clone(),
            id,
            view_id,
        }
    }
}

impl Drop for OwnedGpuTexture {
    fn drop(&mut self) {
        self.device.destroy_texture_view(self.view_id);
        self.device.destroy_texture(self.id);
    }
}

/// 单窗口 / 单离屏目标的持久纹理与提交事务状态（全帧与局部更新均直接原位渲染，零全屏暂存纹理）。
pub struct PersistentTarget {
    primary: Option<OwnedGpuTexture>,
    width: u16,
    height: u16,
    alloc_width: u16,
    alloc_height: u16,
    format: Option<GpuTextureFormat>,
    scale_bits: u32,
    palette: Option<RenderPalette>,
    subpixel_layout: SubpixelLayout,
    device_epoch: u64,
    generation: u64,
    valid: bool,
    uncommitted_dirty: Damage,
    last_encoded_rects: Vec<RectU32>,
    last_committed_scene_id: Option<u64>,
    last_frame_pure_sdf: bool,
    pending_frame_pure_sdf: Option<bool>,
}

impl PersistentTarget {
    /// 创建初始无效的持久目标；首帧必然执行全帧构建。
    #[must_use]
    pub const fn new() -> Self {
        Self {
            primary: None,
            width: 0,
            height: 0,
            alloc_width: 0,
            alloc_height: 0,
            format: None,
            scale_bits: 0,
            palette: None,
            subpixel_layout: SubpixelLayout::Unknown,
            device_epoch: 0,
            generation: 0,
            valid: false,
            uncommitted_dirty: Damage::none(),
            last_encoded_rects: Vec::new(),
            last_committed_scene_id: None,
            last_frame_pure_sdf: false,
            pending_frame_pure_sdf: None,
        }
    }

    /// 持久纹理单调递增的事务代际号（每次失效/重建严格递增）。
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// 当前持久纹理是否持有完整且与最近成功提交一致的帧内容（允许局部编码）。
    pub const fn is_valid(&self) -> bool {
        self.valid && self.primary.is_some()
    }

    /// 是否持有全屏局部编码暂存纹理（Render-Graph v3 下所有局部提交均原位裁剪执行，恒为 `false`）。
    pub const fn has_scratch_texture(&self) -> bool {
        false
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

    /// 后端无关持久纹理句柄（经 [`RenderDevice`] 分配时为 `Some`）。
    pub fn texture_id(&self) -> Option<TextureId> {
        self.primary.as_ref().map(|p| p.id)
    }

    /// 后端无关持久纹理视图句柄（经 [`RenderDevice`] 分配时为 `Some`）。
    pub fn view_id(&self) -> Option<TextureViewId> {
        self.primary.as_ref().map(|p| p.view_id)
    }

    /// 持久目标当前分配的像素格式（未初始化时为 `None`）。
    pub const fn format(&self) -> Option<GpuTextureFormat> {
        self.format
    }

    /// 最近一次编码写入本持久纹理的物理像素脏矩形切片（供 `FLIP_SEQUENTIAL` 精确 `R_cur` 呈现使用）。
    pub fn last_encoded_physical_rects(&self) -> &[RectU32] {
        &self.last_encoded_rects
    }

    pub(crate) fn set_last_encoded_rects(&mut self, rects: Vec<RectU32>) {
        self.last_encoded_rects = rects;
    }

    /// 上一次成功提交至持久纹理的帧（及全部未重写区域）是否严格停留在纯 Tier-0 SDF 路径。
    pub(crate) const fn last_frame_was_pure_sdf(&self) -> bool {
        self.last_frame_pure_sdf
    }

    /// 暂存本帧编码阶段的纯 Tier-0 SDF 判定；仅在 [`Self::commit_submitted`] 时提交生效。
    pub(crate) fn set_pending_frame_pure_sdf(&mut self, pure_sdf: bool) {
        self.pending_frame_pure_sdf = Some(pure_sdf);
    }

    /// 底层已分配持久纹理的物理像素尺寸 `(alloc_width, alloc_height)`。
    pub(crate) const fn alloc_size(&self) -> (u32, u32) {
        (self.alloc_width as u32, self.alloc_height as u32)
    }

    /// 立即作废当前持久纹理状态（resize、scale/format/palette 变更、设备丢失或 `present` 失败时调用）。
    pub fn invalidate(&mut self) {
        self.valid = false;
        self.uncommitted_dirty = Damage::none();
        self.last_encoded_rects.clear();
        self.last_committed_scene_id = None;
        self.last_frame_pure_sdf = false;
        self.pending_frame_pure_sdf = None;
        self.generation = self.generation.wrapping_add(1).max(1);
    }

    /// 释放 GPU 纹理对象并作废状态（设备丢失重建前调用）。
    pub fn drop_texture(&mut self) {
        self.primary = None;
        self.width = 0;
        self.height = 0;
        self.alloc_width = 0;
        self.alloc_height = 0;
        self.format = None;
        self.device_epoch = 0;
        self.invalidate();
    }

    /// 结合渲染器设备代际 `device_epoch` 经 [`PlatformDevice`]（[`RenderDevice`]）分配并校验持久纹理。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure_compatible_for_epoch(
        &mut self,
        device: &PlatformDevice,
        device_epoch: u64,
        width: u16,
        height: u16,
        format: GpuTextureFormat,
        scale: f32,
        palette: RenderPalette,
        subpixel_layout: SubpixelLayout,
    ) -> TextureViewId {
        let max_dim = device.capabilities().max_texture_dimension_2d;
        let need_grow = width > self.alloc_width || height > self.alloc_height;
        let need_shrink = (self.alloc_width > 512
            && u32::from(width.max(1)).saturating_mul(2) < u32::from(self.alloc_width))
            || (self.alloc_height > 512
                && u32::from(height.max(1)).saturating_mul(2) < u32::from(self.alloc_height));
        let need_realloc = self.primary.is_none()
            || self.device_epoch != device_epoch
            || self.format != Some(format)
            || need_grow
            || need_shrink;
        if need_realloc {
            let alloc_w = bucket_dim(width, max_dim);
            let alloc_h = bucket_dim(height, max_dim);
            self.primary = None;
            self.primary = Some(OwnedGpuTexture::create(
                device,
                "zenui persistent render target",
                u32::from(alloc_w),
                u32::from(alloc_h),
                format,
                GpuTextureUsages::RENDER_ATTACHMENT
                    | GpuTextureUsages::TEXTURE_BINDING
                    | GpuTextureUsages::COPY_SRC
                    | GpuTextureUsages::COPY_DST,
            ));
            self.width = width;
            self.height = height;
            self.alloc_width = alloc_w;
            self.alloc_height = alloc_h;
            self.format = Some(format);
            self.device_epoch = device_epoch;
            self.scale_bits = scale.to_bits();
            self.palette = Some(palette);
            self.subpixel_layout = subpixel_layout;
            self.invalidate();
        } else if self.width != width
            || self.height != height
            || self.scale_bits != scale.to_bits()
            || self.palette != Some(palette)
            || self.subpixel_layout != subpixel_layout
        {
            self.width = width;
            self.height = height;
            self.scale_bits = scale.to_bits();
            self.palette = Some(palette);
            self.subpixel_layout = subpixel_layout;
            self.invalidate();
        }
        self.primary
            .as_ref()
            .expect("persistent primary initialized")
            .view_id
    }

    /// 计算本帧必须重绘的有效脏区：`frame_damage ∪ uncommitted_dirty`。
    pub fn effective_damage(&self, frame_damage: &Damage, viewport: Viewport) -> Damage {
        let mut combined = self.uncommitted_dirty.clone();
        combined.absorb(frame_damage, viewport);
        combined
    }

    /// 记录尚未提交到 GPU 的脏区（例如 `Timeout`/`Occluded` 或渲染失败前保留，避免丢脏）。
    pub fn note_uncommitted(&mut self, damage: &Damage, viewport: Viewport) {
        self.pending_frame_pure_sdf = None;
        if !self.valid {
            return;
        }
        self.uncommitted_dirty.absorb(damage, viewport);
    }

    /// 在命令队列提交成功后提交本帧事务：清空未提交脏区并确认持久纹理有效。
    pub fn commit_submitted(&mut self, scene_id: u64, was_full_frame: bool) {
        let pending_pure = self.pending_frame_pure_sdf.take();
        if was_full_frame || self.valid {
            self.valid = true;
            self.uncommitted_dirty = Damage::none();
            self.last_committed_scene_id = Some(scene_id);
            self.last_frame_pure_sdf = pending_pure.unwrap_or(false);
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
