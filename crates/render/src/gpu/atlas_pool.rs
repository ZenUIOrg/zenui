//! 按格式分离的多页 Shelf-LRU GPU 纹理图集池（`#![forbid(unsafe_code)]`）。
//!
//! 关键不变量：
//! 1. **零全图集 CPU 镜像**：稳态下 CPU 仅持有轻量货架元数据与待上传瓦片列表，上传完即清空，
//!    彻底省去每页 1–4 MiB 的双倍常驻内存；
//! 2. **按格式严格分池**：`MaskR8`（`R8Unorm` 单色字形/图标/tofu）、`LcdRgba8`（`Rgba8Unorm` 物理
//!    从左到右 `(left, center, right)` 空间亚像素覆盖率）与 `ColorRgba8`（`Rgba8Unorm` 预乘
//!    `CBDT`/`CBLC`/`sbix`/`COLRv0`/`COLRv1` 彩色字形）各自独立分页；
//! 3. **帧内 Pinning + 真实 LRU 驱逐**：凡本帧命中或新分配的页均以 `pinned_frame == current_frame`
//!    锁定，绝不在帧中驱逐本帧活跃精灵引用的页；满页后优先驱逐 `pinned_frame < current_frame` 且
//!    `last_used_frame` 最小的老页，回收前整页 GPU 归零，杜绝双线性保护环外陈旧纹素渗入；
//! 4. **严格子先父后析构**：所有页的 `BindGroupId` 在共享采样器与父 `BindSlotLayoutId` 之前销毁，
//!    销毁后严格归零 `LiveResourceCounts::ZERO`。

use zenui_gpu::{
    AddressMode, BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId,
    BindSlotResource, Extent3d, FilterMode, Origin3d, RenderDevice, SamplerDescriptor, SamplerId,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureFormat, TextureId,
    TextureUsages, TextureViewDescriptor, TextureViewId,
};

use super::PlatformDevice;

/// 单页图集边长（1024×1024）。
pub(super) const ATLAS_DIM: u32 = 1024;
pub(super) const ATLAS_DIM_F32: f32 = ATLAS_DIM as f32;
/// 单个内容瓦片最大边长（含四周 1px 透明保护环后最多 258px）。
pub(super) const MAX_TILE_DIM: u16 = 256;

/// 多页图集池格式分类。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum AtlasPageKind {
    /// 单通道 `R8Unorm` 掩码图集（单色字形、矢量图标与缺字替换标记）。
    #[default]
    MaskR8,
    /// `Rgba8Unorm` 物理从左到右 `(left, center, right)` 空间亚像素覆盖率图集（`.rgb` 存空间覆盖率）。
    LcdRgba8,
    /// `Rgba8Unorm` 预乘彩色图集（`CBDT`/`CBLC`/`sbix` PNG 与 `COLRv0`/`COLRv1` 彩色字形）。
    ColorRgba8,
}

impl AtlasPageKind {
    #[inline]
    pub(super) const fn bytes_per_pixel(self) -> u32 {
        match self {
            Self::MaskR8 => 1,
            Self::LcdRgba8 | Self::ColorRgba8 => 4,
        }
    }

    #[inline]
    pub(super) const fn texture_format(self) -> TextureFormat {
        match self {
            Self::MaskR8 => TextureFormat::R8Unorm,
            Self::LcdRgba8 | Self::ColorRgba8 => TextureFormat::Rgba8Unorm,
        }
    }

    #[inline]
    pub(super) const fn page_label(self) -> &'static str {
        match self {
            Self::MaskR8 => "zenui sdf mask atlas r8 page",
            Self::LcdRgba8 => "zenui sdf lcd atlas rgba8 page",
            Self::ColorRgba8 => "zenui sdf color atlas rgba8 page",
        }
    }
}

/// 跨全部图集页与原生图像共享的一组非比较采样器（`Nearest` + `Linear` + `Trilinear`，严格子先父后析构）。
pub(super) struct SharedAtlasSamplers {
    device: PlatformDevice,
    pub(super) nearest: SamplerId,
    pub(super) linear: SamplerId,
    pub(super) trilinear: SamplerId,
}

impl SharedAtlasSamplers {
    pub(super) fn new(device: &PlatformDevice) -> Self {
        let nearest = device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui sdf atlas nearest"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Nearest,
                min_filter: FilterMode::Nearest,
                mipmap_filter: FilterMode::Nearest,
            })
            .expect("sdf atlas nearest sampler");
        let linear = device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui sdf atlas linear"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Nearest,
            })
            .expect("sdf atlas linear sampler");
        let trilinear = device
            .create_sampler(&SamplerDescriptor {
                label: Some("zenui sdf image trilinear"),
                address_mode_u: AddressMode::ClampToEdge,
                address_mode_v: AddressMode::ClampToEdge,
                address_mode_w: AddressMode::ClampToEdge,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                mipmap_filter: FilterMode::Linear,
            })
            .expect("sdf image trilinear sampler");
        Self {
            device: device.clone(),
            nearest,
            linear,
            trilinear,
        }
    }
}

impl Drop for SharedAtlasSamplers {
    fn drop(&mut self) {
        self.device.destroy_sampler(self.trilinear);
        self.device.destroy_sampler(self.linear);
        self.device.destroy_sampler(self.nearest);
    }
}

struct AtlasPageGpu {
    device: PlatformDevice,
    texture: TextureId,
    view: TextureViewId,
    bind_group: BindGroupId,
}

impl Drop for AtlasPageGpu {
    fn drop(&mut self) {
        self.device.destroy_bind_group(self.bind_group);
        self.device.destroy_texture_view(self.view);
        self.device.destroy_texture(self.texture);
    }
}

/// 单行货架分配记录。
#[derive(Clone, Copy, Debug)]
struct Shelf {
    y: u16,
    height: u16,
    cursor_x: u16,
}

struct AtlasPage {
    shelves: Vec<Shelf>,
    next_y: u16,
    last_used_frame: u64,
    pinned_frame: u64,
    needs_gpu_clear: bool,
    gpu: Option<AtlasPageGpu>,
}

impl AtlasPage {
    fn new(frame_seq: u64) -> Self {
        Self {
            shelves: Vec::new(),
            next_y: 0,
            last_used_frame: frame_seq,
            pinned_frame: frame_seq,
            needs_gpu_clear: false,
            gpu: None,
        }
    }

    fn shelf_alloc(&mut self, alloc_w: u16, alloc_h: u16) -> Option<(u16, u16)> {
        let mut best_idx: Option<usize> = None;
        let mut best_waste = u16::MAX;
        for (i, shelf) in self.shelves.iter().enumerate() {
            if alloc_h <= shelf.height
                && shelf.height <= alloc_h.saturating_mul(2).max(alloc_h + 8)
                && u32::from(shelf.cursor_x) + u32::from(alloc_w) <= ATLAS_DIM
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
        if let Some(i) = best_idx {
            let shelf = &mut self.shelves[i];
            let x = shelf.cursor_x;
            let y = shelf.y;
            shelf.cursor_x += alloc_w;
            return Some((x, y));
        }

        if u32::from(self.next_y) + u32::from(alloc_h) > ATLAS_DIM {
            return None;
        }
        let y = self.next_y;
        self.next_y += alloc_h;
        self.shelves.push(Shelf {
            y,
            height: alloc_h,
            cursor_x: alloc_w,
        });
        Some((0, y))
    }

    fn reset_for_reuse(&mut self, frame_seq: u64) {
        self.shelves.clear();
        self.next_y = 0;
        self.last_used_frame = frame_seq;
        self.pinned_frame = frame_seq;
        if self.gpu.is_some() {
            self.needs_gpu_clear = true;
        }
    }
}

/// 待上传的单个瓦片（已含四周 1px 透明保护环，零全图集常驻 CPU 镜像）。
struct PendingTileUpload {
    page: u16,
    outer_x: u16,
    outer_y: u16,
    outer_w: u16,
    outer_h: u16,
    bytes: Vec<u8>,
}

/// 单个多页分配结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PoolAllocResult {
    pub(super) page: u16,
    /// 含 1px 保护环的外框左上角 X（内容始于 `outer_x + 1`）。
    pub(super) outer_x: u16,
    /// 含 1px 保护环的外框左上角 Y（内容始于 `outer_y + 1`）。
    pub(super) outer_y: u16,
    /// 若本次分配触发了非锁定老页 LRU 驱逐，返回被驱逐页下标，调用方须立即修剪对应缓存项。
    pub(super) evicted_page: Option<u16>,
}

/// 单一纹理格式的多页 Shelf-LRU 图集池。
pub(super) struct ShelfLruAtlasPool {
    kind: AtlasPageKind,
    max_pages: usize,
    pages: Vec<AtlasPage>,
    pending: Vec<PendingTileUpload>,
    evictions: u64,
}

impl ShelfLruAtlasPool {
    pub(super) fn new(kind: AtlasPageKind, max_pages: usize) -> Self {
        Self {
            kind,
            max_pages: max_pages.max(1),
            pages: Vec::new(),
            pending: Vec::new(),
            evictions: 0,
        }
    }

    #[inline]
    pub(super) fn page_count(&self) -> usize {
        self.pages.len()
    }

    #[inline]
    pub(super) const fn eviction_count(&self) -> u64 {
        self.evictions
    }

    /// 锁定指定页至当前帧，防止本帧后续分配驱逐正在被引用的页。
    #[inline]
    pub(super) fn pin_page(&mut self, page: u16, frame_seq: u64) {
        if let Some(p) = self.pages.get_mut(usize::from(page)) {
            p.last_used_frame = frame_seq;
            p.pinned_frame = frame_seq;
        }
    }

    /// 分配 `(content_w + 2) × (content_h + 2)`（含四周 1px 透明保护环）的瓦片槽位。
    ///
    /// 优先尝试现有页空货架；放不下时按需扩容至 `max_pages`；达上限后选择 `pinned_frame < frame_seq`
    /// 中最久未使用的页原地 LRU 驱逐并回收；若全部页均已在当前帧锁定，返回 `None` 触发局部回退。
    pub(super) fn alloc_tile_with_guard(
        &mut self,
        content_w: u16,
        content_h: u16,
        frame_seq: u64,
    ) -> Option<PoolAllocResult> {
        let alloc_w = content_w.checked_add(2)?;
        let alloc_h = content_h.checked_add(2)?;
        if u32::from(alloc_w) > ATLAS_DIM || u32::from(alloc_h) > ATLAS_DIM {
            return None;
        }

        // 1. 优先复用现有页（从最近活跃页优先，提高单页合批率）。
        for idx in (0..self.pages.len()).rev() {
            if let Some((outer_x, outer_y)) = self.pages[idx].shelf_alloc(alloc_w, alloc_h) {
                self.pages[idx].last_used_frame = frame_seq;
                self.pages[idx].pinned_frame = frame_seq;
                return Some(PoolAllocResult {
                    page: idx as u16,
                    outer_x,
                    outer_y,
                    evicted_page: None,
                });
            }
        }

        // 2. 未达页数上限：直接新增一页，零驱逐、零打断本帧。
        if self.pages.len() < self.max_pages {
            let page_idx = self.pages.len();
            let mut page = AtlasPage::new(frame_seq);
            let (outer_x, outer_y) = page.shelf_alloc(alloc_w, alloc_h)?;
            self.pages.push(page);
            return Some(PoolAllocResult {
                page: page_idx as u16,
                outer_x,
                outer_y,
                evicted_page: None,
            });
        }

        // 3. 达页数上限：查找 `pinned_frame < frame_seq` 中 `last_used_frame` 最小的老页执行 LRU 驱逐。
        let victim = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.pinned_frame < frame_seq)
            .min_by_key(|(_, p)| p.last_used_frame)
            .map(|(i, _)| i)?;

        let victim_u16 = victim as u16;
        self.pending.retain(|u| u.page != victim_u16);
        self.pages[victim].reset_for_reuse(frame_seq);
        self.evictions = self.evictions.saturating_add(1);
        let (outer_x, outer_y) = self.pages[victim].shelf_alloc(alloc_w, alloc_h)?;
        Some(PoolAllocResult {
            page: victim_u16,
            outer_x,
            outer_y,
            evicted_page: Some(victim_u16),
        })
    }

    /// 将单块已完成 CPU 光栅化（含 1px 透明保护环）的紧凑字节切片排入本帧上传队列。
    pub(super) fn enqueue_tile_upload(
        &mut self,
        page: u16,
        outer_x: u16,
        outer_y: u16,
        outer_w: u16,
        outer_h: u16,
        bytes: Vec<u8>,
    ) {
        let expected =
            usize::from(outer_w) * usize::from(outer_h) * (self.kind.bytes_per_pixel() as usize);
        debug_assert_eq!(bytes.len(), expected);
        self.pending.push(PendingTileUpload {
            page,
            outer_x,
            outer_y,
            outer_w,
            outer_h,
            bytes,
        });
    }

    /// 惰性创建各活跃页 GPU 纹理与绑定组，清空被 LRU 回收的旧页并冲刷全部待上传瓦片。
    pub(super) fn flush_to_gpu(
        &mut self,
        device: &PlatformDevice,
        bgl: BindSlotLayoutId,
        samplers: &SharedAtlasSamplers,
    ) {
        let bpp = self.kind.bytes_per_pixel();
        let format = self.kind.texture_format();
        let label = self.kind.page_label();

        // 确保每张被上传或待清零的页已建立 GPU 纹理与绑定组。
        #[cfg(test)]
        let page_usage =
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST | TextureUsages::COPY_SRC;
        #[cfg(not(test))]
        let page_usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;

        for page in &mut self.pages {
            if page.gpu.is_none() && (!page.shelves.is_empty() || page.needs_gpu_clear) {
                let texture = device
                    .create_texture(&TextureDescriptor::d2(
                        Some(label),
                        ATLAS_DIM,
                        ATLAS_DIM,
                        format,
                        page_usage,
                    ))
                    .expect("atlas page texture");
                let view = device
                    .create_texture_view(texture, &TextureViewDescriptor::default())
                    .expect("atlas page view");
                let bind_group = device
                    .create_bind_group(&BindGroupDescriptor {
                        label: Some("zenui sdf atlas page bg"),
                        layout: bgl,
                        entries: &[
                            BindSlotEntry {
                                binding: 0,
                                resource: BindSlotResource::TextureView(view),
                            },
                            BindSlotEntry {
                                binding: 1,
                                resource: BindSlotResource::Sampler(samplers.nearest),
                            },
                            BindSlotEntry {
                                binding: 2,
                                resource: BindSlotResource::Sampler(samplers.linear),
                            },
                        ],
                    })
                    .expect("atlas page bind group");
                page.gpu = Some(AtlasPageGpu {
                    device: device.clone(),
                    texture,
                    view,
                    bind_group,
                });
                // 新创建的纹理在底层已初始化为零，无需重复清零。
                page.needs_gpu_clear = false;
            }
        }

        // 对被 LRU 回收复用的既有 GPU 页执行整页分块归零（零常驻 CPU 镜像，仅复用一块 256 行临时零块）。
        let any_clear = self.pages.iter().any(|p| p.needs_gpu_clear);
        if any_clear {
            const CLEAR_CHUNK_ROWS: u32 = 256;
            let row_bytes = ATLAS_DIM * bpp;
            let zeros = vec![0_u8; (row_bytes * CLEAR_CHUNK_ROWS) as usize];
            for page in &mut self.pages {
                if !page.needs_gpu_clear {
                    continue;
                }
                if let Some(gpu) = page.gpu.as_ref() {
                    let mut y = 0_u32;
                    while y < ATLAS_DIM {
                        let rows = CLEAR_CHUNK_ROWS.min(ATLAS_DIM - y);
                        device
                            .write_texture_region(
                                TextureCopyOrigin {
                                    texture: gpu.texture,
                                    mip_level: 0,
                                    origin: Origin3d::d2(0, y),
                                },
                                &zeros[..(row_bytes * rows) as usize],
                                TextureDataLayout {
                                    offset: 0,
                                    bytes_per_row: row_bytes,
                                    rows_per_image: Some(rows),
                                },
                                Extent3d::d2(ATLAS_DIM, rows),
                            )
                            .expect("atlas page clear");
                        y += rows;
                    }
                }
                page.needs_gpu_clear = false;
            }
        }

        // 逐瓦片增量上传（每个瓦片已自带 1px 零值保护环），随后立即释放上传缓冲。
        for upload in self.pending.drain(..) {
            let Some(gpu) = self
                .pages
                .get(usize::from(upload.page))
                .and_then(|p| p.gpu.as_ref())
            else {
                continue;
            };
            let w = u32::from(upload.outer_w);
            let h = u32::from(upload.outer_h);
            if w == 0 || h == 0 {
                continue;
            }
            device
                .write_texture_region(
                    TextureCopyOrigin {
                        texture: gpu.texture,
                        mip_level: 0,
                        origin: Origin3d::d2(u32::from(upload.outer_x), u32::from(upload.outer_y)),
                    },
                    &upload.bytes,
                    TextureDataLayout {
                        offset: 0,
                        bytes_per_row: w * bpp,
                        rows_per_image: Some(h),
                    },
                    Extent3d::d2(w, h),
                )
                .expect("atlas tile upload");
        }
    }

    #[inline]
    pub(super) fn page_bind_group(&self, page: u16) -> Option<BindGroupId> {
        self.pages
            .get(usize::from(page))
            .and_then(|p| p.gpu.as_ref())
            .map(|g| g.bind_group)
    }

    /// 销毁全部 GPU 页资源并清空货架（格式变化重建 `SdfPipelines` 前调用）。
    pub(super) fn clear_all(&mut self) {
        self.pending.clear();
        self.pages.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::PlatformBackend;
    use crate::gpu::sdf_atlas::SdfMaskAtlas;
    use zenui_gpu::{DeviceRequest, LiveResourceCounts, RenderBackend};

    #[test]
    fn shelf_lru_grows_pages_pins_current_frame_and_evicts_oldest_unpinned_page() {
        let mut pool = ShelfLruAtlasPool::new(AtlasPageKind::ColorRgba8, 2);
        // 第 1 帧填满第 0 页（4×4 个 254×254 内容块，每个含保护环 256×256 = 恰好占满 1024×1024）。
        for _ in 0..16 {
            let res = pool
                .alloc_tile_with_guard(254, 254, 1)
                .expect("frame 1 page 0");
            assert_eq!(res.page, 0);
            assert_eq!(res.evicted_page, None);
        }
        assert_eq!(pool.page_count(), 1);

        // 第 2 帧再填满第 1 页（不驱逐第 0 页，直接扩容）。
        for _ in 0..16 {
            let res = pool
                .alloc_tile_with_guard(254, 254, 2)
                .expect("frame 2 page 1");
            assert_eq!(res.page, 1);
            assert_eq!(res.evicted_page, None);
        }
        assert_eq!(pool.page_count(), 2);

        // 第 3 帧先锁定第 0 页，再申请新块：必须驱逐未锁定的第 1 页而非已锁定的第 0 页！
        pool.pin_page(0, 3);
        let evicted = pool
            .alloc_tile_with_guard(254, 254, 3)
            .expect("frame 3 evicts unpinned page 1");
        assert_eq!(evicted.page, 1);
        assert_eq!(evicted.evicted_page, Some(1));
        assert_eq!(pool.eviction_count(), 1);

        // 第 3 帧填满刚回收的第 1 页后，两页均已锁定于第 3 帧：继续分配必须安全返回 `None` 绝不破坏在途帧。
        for _ in 0..15 {
            let res = pool
                .alloc_tile_with_guard(254, 254, 3)
                .expect("fill remaining page 1");
            assert_eq!(res.page, 1);
            assert_eq!(res.evicted_page, None);
        }
        assert!(
            pool.alloc_tile_with_guard(254, 254, 3).is_none(),
            "all pages pinned in frame 3 must refuse mid-frame eviction"
        );
    }

    #[test]
    fn gpu_multipage_pool_uploads_evicts_clears_and_drops_to_zero_live_resources() {
        let Ok(device) =
            PlatformBackend::default().create_headless_device(&DeviceRequest::default())
        else {
            return;
        };
        let bgl = SdfMaskAtlas::create_bind_group_layout(&device);
        {
            let samplers = SharedAtlasSamplers::new(&device);
            let mut pool = ShelfLruAtlasPool::new(AtlasPageKind::ColorRgba8, 1);
            for i in 0..16 {
                let alloc = pool
                    .alloc_tile_with_guard(254, 254, 1)
                    .expect("alloc frame 1");
                let mut tile = vec![0_u8; 256 * 256 * 4];
                if i == 0 {
                    // 仅内容区域写入非零红色像素，保护环保持透明。
                    for y in 1..255 {
                        for x in 1..255 {
                            let off = (y * 256 + x) * 4;
                            tile[off] = 255;
                            tile[off + 3] = 255;
                        }
                    }
                }
                pool.enqueue_tile_upload(alloc.page, alloc.outer_x, alloc.outer_y, 256, 256, tile);
            }
            pool.flush_to_gpu(&device, bgl, &samplers);
            assert!(pool.page_bind_group(0).is_some());

            // 第 2 帧触发 LRU 驱逐并重用第 0 页，验证回收页 GPU 整页归零且无泄漏。
            let alloc2 = pool
                .alloc_tile_with_guard(16, 16, 2)
                .expect("evict & reuse frame 2");
            assert_eq!(alloc2.evicted_page, Some(0));
            let tile2 = vec![0_u8; 18 * 18 * 4];
            pool.enqueue_tile_upload(alloc2.page, alloc2.outer_x, alloc2.outer_y, 18, 18, tile2);
            pool.flush_to_gpu(&device, bgl, &samplers);

            // 读回原先有红色像素的 (100, 100) 位置，确认回收整页归零彻底抹除陈旧像素。
            let tex_id = pool.pages[0].gpu.as_ref().expect("gpu").texture;
            let rb = device
                .readback_texture(tex_id, Extent3d::d2(128, 128), TextureFormat::Rgba8Unorm)
                .expect("readback recycled page");
            assert_eq!(
                rb.pixel_4(100, 100),
                Some([0, 0, 0, 0]),
                "LRU-evicted GPU page must be completely zeroed before reuse"
            );
            // `pool` 先于 `samplers` 析构（子 BindGroup 先于父 Sampler）。
        }
        device.destroy_bind_slot_layout(bgl);
        assert_eq!(device.live_resource_counts(), LiveResourceCounts::ZERO);
    }
}
