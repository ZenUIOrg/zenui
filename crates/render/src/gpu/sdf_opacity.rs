//! 纯 SDF 隔离不透明度组（`0 < opacity < 1`）离屏暂存池（`#![forbid(unsafe_code)]`）。
//!
//! 将同帧内全部满足纯 SDF 条件的非嵌套半透明效果组（如 `ButtonPage` 上的 18 个 `opacity-50`
//! 禁用/等待按钮与旋转图标）按 1px 透明保护环货架打包到单张惰性分配的离屏纹理中，
//! 经单次 `LoadOp::Clear(TRANSPARENT)` `RenderPass` 光栅化后，在主目标上按精确 Z-order
//! 以 1:1 最近邻采样乘以 `eff.opacity` 贴回——彻底遵循 CSS Compositing 1 隔离语义且零 Vello 唤醒。

use zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, FilterMode, RenderDevice, SamplerDescriptor, SamplerId, TextureDescriptor,
    TextureFormat, TextureId, TextureUsages, TextureViewId, TransientResourceRole,
};

use super::wgpu_backend::WgpuDevice;

const BUCKET_PX: u32 = 256;
const MAX_OPACITY_ATLAS_DIM: u32 = 2048;
const IDLE_RECLAIM_FRAMES: u32 = 60;

#[derive(Clone, Copy, Debug)]
struct Shelf {
    y: u32,
    height: u32,
    cursor_x: u32,
}

/// 单个隔离不透明度组在离屏纹理中的分配槽位（精确整数像素坐标，不含四周 1px 保护环）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct OpacitySlotAlloc {
    pub(super) x: u32,
    pub(super) y: u32,
    pub(super) w: u32,
    pub(super) h: u32,
}

struct OpacityGpuTexture {
    device: WgpuDevice,
    texture: TextureId,
    view: TextureViewId,
    sampler: SamplerId,
    bind_group: BindGroupId,
    width: u32,
    height: u32,
    format: TextureFormat,
}

impl Drop for OpacityGpuTexture {
    fn drop(&mut self) {
        self.device.destroy_bind_group(self.bind_group);
        self.device.destroy_sampler(self.sampler);
        self.device
            .release_transient_texture(self.texture, self.view);
    }
}

/// 跨帧复用的纯 SDF 不透明度离屏纹理池与货架规划器。
#[derive(Default)]
pub(super) struct SdfOpacityScratch {
    shelves: Vec<Shelf>,
    next_y: u32,
    used_w: u32,
    used_h: u32,
    gpu: Option<OpacityGpuTexture>,
    idle_frames: u32,
}

impl SdfOpacityScratch {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// 帧初清空 CPU 货架规划状态；保留已分配的 GPU 纹理供复写。
    pub(super) fn begin_plan(&mut self) {
        self.shelves.clear();
        self.next_y = 0;
        self.used_w = 0;
        self.used_h = 0;
    }

    /// 尝试在 `[max_dim.min(2048) × max_dim.min(2048)]` 约束内为 `(w, h)` 内容分配含 1px 透明保护环的槽位。
    pub(super) fn alloc_slot(&mut self, w: u32, h: u32, max_dim: u32) -> Option<OpacitySlotAlloc> {
        let cap_dim = max_dim.min(MAX_OPACITY_ATLAS_DIM);
        let alloc_w = w.checked_add(2)?;
        let alloc_h = h.checked_add(2)?;
        if alloc_w > cap_dim || alloc_h > cap_dim {
            return None;
        }
        // 使用既有已分配宽度（若有）作为首选行宽，否则按 `cap_dim` 折行，避免细长纹理。
        let target_row_w = self
            .gpu
            .as_ref()
            .map_or(cap_dim, |g| g.width)
            .max(alloc_w)
            .min(cap_dim);

        let mut best_idx: Option<usize> = None;
        let mut best_waste = u32::MAX;
        for (i, shelf) in self.shelves.iter().enumerate() {
            if alloc_h <= shelf.height
                && shelf.height <= alloc_h.saturating_mul(2).max(alloc_h + 16)
                && shelf.cursor_x.saturating_add(alloc_w) <= target_row_w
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
            self.shelves.push(Shelf {
                y,
                height: alloc_h,
                cursor_x: alloc_w,
            });
            (0, y)
        };

        self.used_w = self.used_w.max(sx + alloc_w);
        self.used_h = self.used_h.max(sy + alloc_h);
        Some(OpacitySlotAlloc {
            x: sx + 1,
            y: sy + 1,
            w,
            h,
        })
    }

    /// 锁定本帧所需的实际纹理尺寸（对齐 256px 桶并尽量复用既有纹理尺寸），供发射 `LayerBlitInstance` UV。
    pub(super) fn finalize_plan(
        &mut self,
        max_dim: u32,
        format: TextureFormat,
    ) -> Option<(u32, u32)> {
        if self.used_w == 0 || self.used_h == 0 {
            return None;
        }
        let cap_dim = max_dim.min(MAX_OPACITY_ATLAS_DIM);
        let bucket = |v: u32| v.max(1).next_multiple_of(BUCKET_PX).min(cap_dim).max(v);
        let req_w = bucket(self.used_w);
        let req_h = bucket(self.used_h);
        let chosen = match &self.gpu {
            Some(g)
                if g.format == format
                    && g.width >= self.used_w
                    && g.height >= self.used_h
                    && g.width <= req_w.saturating_mul(2).max(512)
                    && g.height <= req_h.saturating_mul(2).max(512) =>
            {
                (g.width, g.height)
            }
            _ => (req_w, req_h),
        };
        Some(chosen)
    }

    /// 惰性分配或重建与 `req_size` 严格一致的 GPU 纹理与最近邻采样绑定组。
    ///
    /// 显式接受调用方传入的规划尺寸 `req_size`，确保即便 60 帧闲置回收释放了旧纹理后，
    /// 增量规划快路径再次命中不透明度组时也能立即按原槽位尺寸无损重建 GPU 纹理与绑定组。
    pub(super) fn ensure_gpu(
        &mut self,
        device: &WgpuDevice,
        format: TextureFormat,
        bgl: BindSlotLayoutId,
        req_size: (u32, u32),
    ) -> Option<(TextureViewId, BindGroupId, (u32, u32))> {
        let (tw, th) = req_size;
        if tw == 0 || th == 0 {
            return None;
        }
        self.idle_frames = 0;
        let reuse = self
            .gpu
            .as_ref()
            .is_some_and(|g| g.width == tw && g.height == th && g.format == format);
        if !reuse {
            self.gpu = None;
            let (texture, view) = device
                .acquire_transient_texture(
                    TransientResourceRole::IsolationLayer,
                    &TextureDescriptor::d2(
                        Some("zenui sdf opacity scratch"),
                        tw,
                        th,
                        format,
                        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                    ),
                )
                .expect("opacity scratch texture");
            let sampler = device
                .create_sampler(&SamplerDescriptor {
                    label: Some("zenui sdf opacity nearest"),
                    address_mode_u: AddressMode::ClampToEdge,
                    address_mode_v: AddressMode::ClampToEdge,
                    address_mode_w: AddressMode::ClampToEdge,
                    mag_filter: FilterMode::Nearest,
                    min_filter: FilterMode::Nearest,
                    mipmap_filter: FilterMode::Nearest,
                })
                .expect("opacity sampler");
            let bind_group = device
                .create_bind_group(&BindGroupDescriptor {
                    label: Some("zenui sdf opacity bg"),
                    layout: bgl,
                    entries: &[
                        BindSlotEntry {
                            binding: 0,
                            resource: BindSlotResource::TextureView(view),
                        },
                        BindSlotEntry {
                            binding: 1,
                            resource: BindSlotResource::Sampler(sampler),
                        },
                    ],
                })
                .expect("opacity bind group");
            self.gpu = Some(OpacityGpuTexture {
                device: device.clone(),
                texture,
                view,
                sampler,
                bind_group,
                width: tw,
                height: th,
                format,
            });
        }
        let g = self.gpu.as_ref().expect("opacity gpu initialized");
        Some((g.view, g.bind_group, (g.width, g.height)))
    }

    /// 连续 60 帧无隔离不透明度组时自动回收离屏纹理，零稳态显存残留。
    pub(super) fn note_idle_frame(&mut self) {
        if self.gpu.is_some() {
            self.idle_frames = self.idle_frames.saturating_add(1);
            if self.idle_frames >= IDLE_RECLAIM_FRAMES {
                self.gpu = None;
                self.idle_frames = 0;
            }
        }
    }

    /// 目标格式变化时立即释放纹理（等待下次按需重建）。
    pub(super) fn clear_for_format_change(&mut self) {
        self.gpu = None;
        self.idle_frames = 0;
    }
}
