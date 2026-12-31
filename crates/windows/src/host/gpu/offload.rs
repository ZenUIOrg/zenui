//! DirectComposition 硬件合成器动效离载引擎与帧节拍调度。
//!
//! 将 `zenui-render` 经严格视觉等价契约筛出的无限匀速旋转矢量图标（含单一隔离不透明度组
//! 精确代数等效色烘焙，8 位量化误差 ≤ 1 LSB）交由 Windows DirectComposition 在零 CPU 唤醒、零 `d3d11.dll` 依赖下
//! 以显示器原生刷新率（60–360Hz）独立旋转：
//!
//! 1. **零 D3D11 单图集共享交换链**：仅在首次挂载离载图层时惰性创建一张 `128×128`（按需扩至
//!    `256×256`）的 `Bgra8Unorm` `PreMultiplied` 原生 `Dx12Surface` 组合交换链（仅 128–512 KiB VRAM），
//!    将其锚定于 `DCompWindowState` 根视觉下的 0×0 裁剪锚点视觉并直接经 `raw_swap_chain()` 供所有旋转
//!    视觉通过 `SetContent` 共享；仅在精灵内容新增或变化时写入并呈现一次，稳态零重传；
//! 2. **严格 DComp 属性求值序**：`Content -> Clip(瓦片+1px保护环) -> RotateTransform(图集局部枢轴
//!    pivot_phys - offset_px + IDCompositionAnimation) -> Offset(物理原点)`；`IDCompositionVisual`
//!    对内容与裁剪先在视觉局部空间施加 `SetTransform`，再叠加 `SetOffsetX`/`SetOffsetY` 平移到父视觉
//!    坐标系，因此旋转中心必须扣回视觉偏移量，避免精灵绕远点公转；祖先圆角/矩形裁剪挂载于外层
//!    未旋转 `clip_visual` 上，避免裁剪盒随图标一起旋转；
//! 3. **原子单 VBlank 切换**：挂载与卸载前若距下一 VBlank 不足 0.6ms 先 `DwmFlush()` 避开边界，
//!    主交换链绘制并经 `Dx12Device::signal_and_wait_fence` 确认 VRAM 落地后，紧邻执行 `present` 与
//!    `dcomp.commit()`，消除双绘或空白闪烁；
//! 4. **严格 COM 析构序**：`WindowHost` 字段顺序保证 `offload` 严格先于 `dcomp` 释放，且每次
//!    `clear()`/`Drop` 先执行 `SetContent(None)` 与 `RemoveAllVisuals()` 解除视觉对图集交换链引用。

use std::time::Duration;

use windows::Win32::Graphics::DirectComposition::{
    DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR, DCOMPOSITION_BORDER_MODE_SOFT,
    DCOMPOSITION_FRAME_STATISTICS, IDCompositionAnimation, IDCompositionDevice,
    IDCompositionRectangleClip, IDCompositionRotateTransform, IDCompositionVisual,
};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Dxgi::IDXGISwapChain3;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows_core::IUnknown;
#[cfg(test)]
use windows_core::Interface as _;
use zenui_dx12::{Dx12Device, Dx12Surface, PresentOutcome};
use zenui_gpu::{
    AcquireOutcome, Extent3d, Origin3d, RenderDevice, RenderSurface, SurfaceAlphaMode,
    SurfaceConfig, TextureCopyOrigin, TextureDataLayout,
};
use zenui_render::{
    CompositorAnimation, CompositorAnimationId, CompositorClip, CompositorOffloadLayer,
    CompositorSpriteSpec, Scene, rasterize_compositor_icon_bgra,
};

use crate::host::gpu::DCompWindowState;
use crate::host::window::MOTION_TIMER;
use crate::host::{Host, WindowHost};

/// 初始共享精灵图集边长（`128×128 × 4B × 2 = 128 KiB` VRAM）。
const INITIAL_ATLAS_DIM: u32 = 128;
/// 共享精灵图集最大边长（`256×256 × 4B × 2 = 512 KiB` VRAM，可容纳 32+ 个旋转图标）。
const MAX_ATLAS_DIM: u32 = 256;
/// 挂载/卸载原子切换的 VBlank 边界安全余量（0.6ms）。
const VBLANK_STRADDLE_GUARD_NUM: i64 = 6;
const VBLANK_STRADDLE_GUARD_DEN: i64 = 10_000;

/// 图集内单块已光栅化图标瓦片（含四周 1px 透明保护环）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AtlasTile {
    /// 瓦片外围（含 1px 保护环）在图集中的左上角像素坐标 X。
    padded_x: u16,
    /// 瓦片外围（含 1px 保护环）在图集中的左上角像素坐标 Y。
    padded_y: u16,
    /// 瓦片外围总宽（`content_w + 2`）。
    padded_w: u16,
    /// 瓦片外围总高（`content_h + 2`）。
    padded_h: u16,
    /// 内容相对 `icon_origin_phys` 的整数像素偏移 X。
    bearing_x: i16,
    /// 内容相对 `icon_origin_phys` 的整数像素偏移 Y。
    bearing_y: i16,
}

#[derive(Clone, Copy)]
struct AtlasShelf {
    y: u16,
    height: u16,
    cursor_x: u16,
}

/// 测试诊断：单个活跃离载图层的位姿、图集瓦片槽位、局部旋转中心与 COM 视觉身份。
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::host) struct ActiveLayerGeometry {
    pub(in crate::host) id: CompositorAnimationId,
    pub(in crate::host) offset_px: (f32, f32),
    pub(in crate::host) local_pivot_px: (f32, f32),
    pub(in crate::host) tile_rect_px: (f32, f32, f32, f32),
    pub(in crate::host) visual_ptr: usize,
    pub(in crate::host) transform_ptr: usize,
}

/// 单个正在由 DComp 驱动的旋转图层及其持有的 COM 对象。
struct ActiveOffloadLayer {
    id: CompositorAnimationId,
    item_index: u32,
    sprite: CompositorSpriteSpec,
    tile: AtlasTile,
    epoch_start_ms: f64,
    phase_deg: f32,
    deg_per_sec: f32,
    period_sec: f64,
    offset_px: (f32, f32),
    local_pivot_px: (f32, f32),
    clip_chain: Vec<CompositorClip>,
    // 以下 COM 字段按子先于父、动画先于变换先于视觉的顺序释放。
    _animation: IDCompositionAnimation,
    rotate_transform: IDCompositionRotateTransform,
    _sprite_clip: IDCompositionRectangleClip,
    sprite_visual: IDCompositionVisual,
    clip_chain_visuals: Vec<(IDCompositionVisual, IDCompositionRectangleClip)>,
}

impl ActiveOffloadLayer {
    /// 挂接到 `offload_root_visual` 的最外层视觉节点（有裁剪链时为最外层裁剪节点，否则为精灵视觉本身）。
    fn root_visual(&self) -> &IDCompositionVisual {
        self.clip_chain_visuals
            .first()
            .map_or(&self.sprite_visual, |(v, _)| v)
    }

    fn detach_content(&self) {
        // 安全：显式解除视觉对共享 `IDXGISwapChain3` 的内容绑定，避免释放顺序残留引用。
        unsafe {
            let _ = self.sprite_visual.SetContent(None::<&IUnknown>);
        }
    }
}

/// 单帧 `sync_stage` 产出的待同步指令，供主渲染路径原子执行 `present` + `dcomp.commit()`。
pub(in crate::host) struct OffloadStageResult {
    /// 已在 DComp 视觉树就绪、本帧主交换链应省略的有序展示项下标列表。
    pub(in crate::host) omitted_items: Vec<u32>,
    /// 本帧是否修改了 DComp 离载视觉树（需随主帧一起调用 `dcomp.commit()`）。
    pub(in crate::host) dcomp_dirty: bool,
    /// 本帧是否发生了图层挂载或卸载切换（需有界围栏等待后与 `present` 同 VBlank 提交）。
    pub(in crate::host) needs_fence_sync: bool,
}

/// 每窗口 DirectComposition 离载合成器状态。
///
/// 析构安全不变量：在 `WindowHost` 中严格声明于 `dcomp` 之前，内部字段按
/// `active_layers -> atlas_surface` 顺序释放。
#[derive(Default)]
pub(in crate::host) struct CompositorOffloadHost {
    active_layers: Vec<ActiveOffloadLayer>,
    realized_ids: Vec<CompositorAnimationId>,
    atlas_dim: u32,
    atlas_cpu_bgra: Vec<u8>,
    atlas_shelves: Vec<AtlasShelf>,
    atlas_next_y: u16,
    atlas_tiles: Vec<(CompositorSpriteSpec, AtlasTile)>,
    atlas_dirty: bool,
    dcomp_commit_pending: bool,
    fence_sync_pending: bool,
    #[cfg(test)]
    in_place_updates: usize,
    atlas_surface: Option<Dx12Surface>,
    atlas_config: Option<SurfaceConfig>,
}

impl CompositorOffloadHost {
    pub(in crate::host) fn new() -> Self {
        Self::default()
    }

    /// 当前实际由 DComp 接管的离载动画 ID 集合（传给 `Scene::cpu_frame_delay`）。
    pub(in crate::host) fn realized_ids(&self) -> &[CompositorAnimationId] {
        &self.realized_ids
    }

    /// 确认本帧待决的 DComp 离载树修改已随 `dcomp.commit()` 实际提交。
    pub(in crate::host) fn mark_committed(&mut self) {
        self.dcomp_commit_pending = false;
        self.fence_sync_pending = false;
    }

    /// 测试诊断：当前活跃离载图层数。
    #[cfg(test)]
    pub(in crate::host) fn active_count(&self) -> usize {
        self.active_layers.len()
    }

    /// 测试诊断：返回各活跃离载图层的位姿、图集瓦片槽位、局部旋转中心与 COM 身份。
    #[cfg(test)]
    pub(in crate::host) fn active_layer_geometries(&self) -> Vec<ActiveLayerGeometry> {
        self.active_layers
            .iter()
            .map(|l| ActiveLayerGeometry {
                id: l.id,
                offset_px: l.offset_px,
                local_pivot_px: l.local_pivot_px,
                tile_rect_px: (
                    f32::from(l.tile.padded_x),
                    f32::from(l.tile.padded_y),
                    f32::from(l.tile.padded_x + l.tile.padded_w),
                    f32::from(l.tile.padded_y + l.tile.padded_h),
                ),
                visual_ptr: l.sprite_visual.as_raw() as usize,
                transform_ptr: l.rotate_transform.as_raw() as usize,
            })
            .collect()
    }

    /// 测试诊断：累计成功命中 `try_update_in_place` 原位更新的次数。
    #[cfg(test)]
    pub(in crate::host) fn in_place_update_count(&self) -> usize {
        self.in_place_updates
    }

    /// 彻底卸除全部离载视觉与共享图集交换链（设备丢失、窗口隐藏/最小化、模态缩放与销毁前调用）。
    pub(in crate::host) fn clear(&mut self, dcomp: Option<&DCompWindowState>) {
        let had_any = !self.active_layers.is_empty()
            || self.atlas_surface.is_some()
            || self.dcomp_commit_pending;
        if let Some(surface) = self.atlas_surface.as_ref() {
            surface.drain_gpu_queue(5_000);
        }
        for layer in &self.active_layers {
            layer.detach_content();
        }
        if let Some(dc) = dcomp {
            // SAFETY: `dc` 持有的 `offload_root_visual` 在调用期有效且位于 UI 线程。
            unsafe {
                let _ = dc.offload_root_visual().RemoveAllVisuals();
            }
            let _ = dc.set_offload_atlas_anchor(None);
        }
        self.active_layers.clear();
        self.realized_ids.clear();
        self.atlas_tiles.clear();
        self.atlas_shelves.clear();
        self.atlas_next_y = 0;
        self.atlas_cpu_bgra.clear();
        self.atlas_dim = 0;
        self.atlas_dirty = false;
        self.dcomp_commit_pending = false;
        self.fence_sync_pending = false;
        #[cfg(test)]
        {
            self.in_place_updates = 0;
        }
        self.atlas_surface = None;
        self.atlas_config = None;
        if had_any && let Some(dc) = dcomp {
            let _ = dc.commit();
        }
    }

    /// 按本帧 `Scene::compositor_plan()` 准备 DComp 离载视觉树变更（不提前调用 `dcomp.commit()`），
    /// 返回主交换链应省略的展示项与同步标志。任何 COM 或交换链异常均安全回退为无离载。
    pub(in crate::host) fn sync_stage(
        &mut self,
        device: &Dx12Device,
        dcomp: Option<&DCompWindowState>,
        scene: &Scene,
        allow_offload: bool,
    ) -> OffloadStageResult {
        let plan = scene.compositor_plan();
        let desired = if allow_offload { plan.layers() } else { &[] };
        let Some(dc) = dcomp else {
            return self.stage_empty(None);
        };
        if desired.is_empty() {
            return self.stage_empty(Some(dc));
        }

        // 若本帧与上一帧的离载图层在身份、几何、裁剪、精灵与动画起算点完全一致，零 COM 写入直接返回。
        if self.matches_current_exact(desired) {
            let omitted = self.collect_omitted_items();
            return OffloadStageResult {
                omitted_items: omitted,
                dcomp_dirty: self.dcomp_commit_pending,
                needs_fence_sync: self.fence_sync_pending,
            };
        }

        // 1. 为本帧所需全部图层确保精灵瓦片已落入共享图集；若图集溢出则重置重排或扩至 256×256。
        let mut desired_tiles: Vec<AtlasTile> = Vec::with_capacity(desired.len());
        let mut packed_ok = true;
        for layer in desired {
            match self.ensure_tile(&layer.sprite) {
                Some(tile) => desired_tiles.push(tile),
                None => {
                    packed_ok = false;
                    break;
                }
            }
        }
        if !packed_ok {
            // 尝试一次紧缩/扩容重打包（128 -> 256）。
            let next_dim = if self.atlas_dim < MAX_ATLAS_DIM {
                MAX_ATLAS_DIM
            } else {
                self.atlas_dim.max(INITIAL_ATLAS_DIM)
            };
            self.reset_atlas_packing(next_dim);
            desired_tiles.clear();
            for layer in desired {
                let Some(tile) = self.ensure_tile(&layer.sprite) else {
                    return self.stage_empty(Some(dc));
                };
                desired_tiles.push(tile);
            }
        }

        // 2. 惰性创建或扩容共享 `PreMultiplied` 原生 DX12 组合交换链，仅在图集脏时写入并呈现一次。
        let atlas_uploaded = self.atlas_dirty || self.atlas_surface.is_none();
        if !self.ensure_atlas_swapchain(device, dc) {
            return self.stage_empty(Some(dc));
        }
        let Some(swap_chain) = self
            .atlas_surface
            .as_ref()
            .map(|s| s.raw_swap_chain().clone())
        else {
            return self.stage_empty(Some(dc));
        };

        // 3. 判定本次是否涉及新增/移除/重排离载项，决定是否执行 VBlank 边界避让与围栏同步。
        let prev_ids: Vec<CompositorAnimationId> = self.realized_ids.clone();
        let topology_changed = prev_ids.len() != desired.len()
            || prev_ids.iter().zip(desired.iter()).any(|(a, b)| *a != b.id);
        let needs_fence_sync = self.fence_sync_pending
            || atlas_uploaded
            || topology_changed
            || self
                .active_layers
                .iter()
                .zip(desired.iter())
                .any(|(cur, want)| cur.item_index != want.item_index);

        let stats = match query_frame_stats_guarded(dc, needs_fence_sync) {
            Some(s) => s,
            None => return self.stage_empty(Some(dc)),
        };

        // 4. 原位复用未变动画时钟的图层（如滚动或纯裁剪变化），仅对新增或参数变化的图层重建 COM 对象。
        if !topology_changed
            && !self.atlas_dirty
            && self.try_update_in_place(dc, desired, &desired_tiles, &stats)
        {
            self.dcomp_commit_pending = true;
            self.fence_sync_pending |= needs_fence_sync;
            let omitted = self.collect_omitted_items();
            return OffloadStageResult {
                omitted_items: omitted,
                dcomp_dirty: self.dcomp_commit_pending,
                needs_fence_sync: self.fence_sync_pending,
            };
        }

        // 5. 重建本窗口离载视觉子树（挂入 `offload_root_visual`，待主交换链 `present` 后原子 `Commit`）。
        let had_existing = !self.active_layers.is_empty();
        let mut next_layers: Vec<ActiveOffloadLayer> = Vec::with_capacity(desired.len());
        let mut old_layers = std::mem::take(&mut self.active_layers);
        for (layer, &tile) in desired.iter().zip(desired_tiles.iter()) {
            let reusable = old_layers
                .iter()
                .position(|old| old.id == layer.id)
                .map(|pos| old_layers.swap_remove(pos));
            match build_or_update_layer(dc.device(), &swap_chain, layer, tile, &stats, reusable) {
                Ok(built) => next_layers.push(built),
                Err(()) => {
                    for l in &old_layers {
                        l.detach_content();
                    }
                    for l in &next_layers {
                        l.detach_content();
                    }
                    return self.stage_empty_with_prior(Some(dc), had_existing);
                }
            }
        }
        for dropped in &old_layers {
            dropped.detach_content();
        }
        drop(old_layers);

        let root = dc.offload_root_visual();
        // 安全：`root` 与 `next_layers` 全部属于当前窗口的 `IDCompositionDevice` 且位于 UI 线程。
        let attach_ok = unsafe {
            let mut res = root.RemoveAllVisuals();
            let mut prev_vis: Option<&IDCompositionVisual> = None;
            for layer in &next_layers {
                if res.is_err() {
                    break;
                }
                let v = layer.root_visual();
                res = match prev_vis {
                    None => root.AddVisual(v, false, None::<&IDCompositionVisual>),
                    Some(prev) => root.AddVisual(v, true, prev),
                };
                prev_vis = Some(v);
            }
            res.is_ok()
        };
        if !attach_ok {
            for l in &next_layers {
                l.detach_content();
            }
            return self.stage_empty_with_prior(Some(dc), had_existing || !next_layers.is_empty());
        }

        self.active_layers = next_layers;
        self.realized_ids = self.active_layers.iter().map(|l| l.id).collect();
        self.atlas_dirty = false;
        self.dcomp_commit_pending = true;
        self.fence_sync_pending |= needs_fence_sync;
        let omitted = self.collect_omitted_items();
        OffloadStageResult {
            omitted_items: omitted,
            dcomp_dirty: self.dcomp_commit_pending,
            needs_fence_sync: self.fence_sync_pending,
        }
    }

    /// 暂存清空离载视觉子树（不提前调用 `dcomp.commit()`），供缩放两阶段同步在 Phase 2 随主帧原子提交。
    pub(in crate::host) fn stage_empty(
        &mut self,
        dcomp: Option<&DCompWindowState>,
    ) -> OffloadStageResult {
        self.stage_empty_with_prior(dcomp, false)
    }

    fn stage_empty_with_prior(
        &mut self,
        dcomp: Option<&DCompWindowState>,
        had_prior_attached: bool,
    ) -> OffloadStageResult {
        let had_active = had_prior_attached || !self.active_layers.is_empty();
        for layer in &self.active_layers {
            layer.detach_content();
        }
        if had_active && let Some(dc) = dcomp {
            // 安全：`offload_root_visual` 由窗口 `DCompWindowState` 持有。
            unsafe {
                let _ = dc.offload_root_visual().RemoveAllVisuals();
            }
        }
        self.active_layers.clear();
        self.realized_ids.clear();
        if had_active {
            self.dcomp_commit_pending = true;
            self.fence_sync_pending = true;
        }
        OffloadStageResult {
            omitted_items: Vec::new(),
            dcomp_dirty: self.dcomp_commit_pending,
            needs_fence_sync: self.fence_sync_pending,
        }
    }

    fn collect_omitted_items(&self) -> Vec<u32> {
        let mut out: Vec<u32> = self.active_layers.iter().map(|l| l.item_index).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    fn matches_current_exact(&self, desired: &[CompositorOffloadLayer]) -> bool {
        if self.active_layers.len() != desired.len() || self.atlas_dirty {
            return false;
        }
        for (cur, want) in self.active_layers.iter().zip(desired.iter()) {
            let CompositorAnimation::LinearInfiniteRotate {
                start_deg,
                deg_per_sec,
                period_sec,
            } = want.animation;
            let want_phase = layer_phase_deg(
                start_deg,
                deg_per_sec,
                period_sec,
                want.sample_time_ms,
                want.epoch_start_ms,
            );
            let geom = compute_sprite_geometry_px(want, cur.tile);
            if cur.id != want.id
                || cur.item_index != want.item_index
                || cur.sprite != want.sprite
                || !animation_identity_matches(
                    cur.epoch_start_ms,
                    cur.phase_deg,
                    cur.deg_per_sec,
                    cur.period_sec,
                    want.epoch_start_ms,
                    want_phase,
                    deg_per_sec,
                    period_sec,
                )
                || (cur.offset_px.0 - geom.offset_px.0).abs() > 1e-3
                || (cur.offset_px.1 - geom.offset_px.1).abs() > 1e-3
                || (cur.local_pivot_px.0 - geom.local_pivot_px.0).abs() > 1e-3
                || (cur.local_pivot_px.1 - geom.local_pivot_px.1).abs() > 1e-3
                || cur.clip_chain.as_slice() != want.clip_chain.as_ref()
            {
                return false;
            }
        }
        true
    }

    fn try_update_in_place(
        &mut self,
        dc: &DCompWindowState,
        desired: &[CompositorOffloadLayer],
        tiles: &[AtlasTile],
        stats: &DCOMPOSITION_FRAME_STATISTICS,
    ) -> bool {
        if self.active_layers.len() != desired.len() || desired.len() != tiles.len() {
            return false;
        }
        if !self
            .active_layers
            .iter()
            .zip(desired.iter().zip(tiles.iter()))
            .all(|(cur, (want, &tile))| {
                cur.id == want.id
                    && cur.tile == tile
                    && cur.clip_chain.len() == want.clip_chain.len()
            })
        {
            return false;
        }
        for (cur, (want, &tile)) in self
            .active_layers
            .iter_mut()
            .zip(desired.iter().zip(tiles.iter()))
        {
            let CompositorAnimation::LinearInfiniteRotate {
                start_deg,
                deg_per_sec,
                period_sec,
            } = want.animation;
            let want_phase = layer_phase_deg(
                start_deg,
                deg_per_sec,
                period_sec,
                want.sample_time_ms,
                want.epoch_start_ms,
            );
            let anim_same = animation_identity_matches(
                cur.epoch_start_ms,
                cur.phase_deg,
                cur.deg_per_sec,
                cur.period_sec,
                want.epoch_start_ms,
                want_phase,
                deg_per_sec,
                period_sec,
            );
            let geom = compute_sprite_geometry_px(want, tile);
            // 安全：所有视觉、变换、裁剪均由当前窗口的 `IDCompositionDevice` 创建且在 UI 线程更新。
            let ok = unsafe {
                let mut res =
                    apply_sprite_geometry(&cur.sprite_visual, &cur.rotate_transform, geom);
                if res.is_ok() && !anim_same {
                    match create_spin_animation(
                        dc.device(),
                        stats,
                        start_deg,
                        deg_per_sec,
                        period_sec,
                    ) {
                        Ok(anim) => {
                            res = cur.rotate_transform.SetAngle(&anim);
                            if res.is_ok() {
                                cur._animation = anim;
                                cur.epoch_start_ms = want.epoch_start_ms;
                                cur.phase_deg = want_phase;
                                cur.deg_per_sec = deg_per_sec;
                                cur.period_sec = period_sec;
                            }
                        }
                        Err(()) => return false,
                    }
                }
                if res.is_ok() {
                    for ((_, clip_com), clip_desc) in
                        cur.clip_chain_visuals.iter().zip(want.clip_chain.iter())
                    {
                        if apply_rect_clip(clip_com, clip_desc, want.dpi_scale).is_err() {
                            return false;
                        }
                    }
                }
                res.is_ok()
            };
            if !ok {
                return false;
            }
            cur.item_index = want.item_index;
            cur.sprite = want.sprite.clone();
            cur.offset_px = geom.offset_px;
            cur.local_pivot_px = geom.local_pivot_px;
            cur.clip_chain.clear();
            cur.clip_chain.extend_from_slice(&want.clip_chain);
        }
        #[cfg(test)]
        {
            self.in_place_updates += 1;
        }
        true
    }

    fn reset_atlas_packing(&mut self, new_dim: u32) {
        self.atlas_dim = new_dim;
        self.atlas_cpu_bgra.clear();
        self.atlas_cpu_bgra
            .resize((new_dim * new_dim * 4) as usize, 0);
        self.atlas_shelves.clear();
        self.atlas_next_y = 0;
        self.atlas_tiles.clear();
        self.atlas_dirty = true;
    }

    fn ensure_tile(&mut self, spec: &CompositorSpriteSpec) -> Option<AtlasTile> {
        if let Some((_, tile)) = self.atlas_tiles.iter().find(|(s, _)| s == spec) {
            return Some(*tile);
        }
        if self.atlas_dim == 0 {
            self.reset_atlas_packing(INITIAL_ATLAS_DIM);
        }
        let raster = rasterize_compositor_icon_bgra(spec)?;
        let pw = raster.width.checked_add(2)?;
        let ph = raster.height.checked_add(2)?;
        let (x, y) = self.alloc_atlas_slot(pw, ph)?;
        let dim = self.atlas_dim as usize;
        let pwu = usize::from(pw);
        let phu = usize::from(ph);
        let xu = usize::from(x);
        let yu = usize::from(y);
        for row in 0..phu {
            let src_off = row * pwu * 4;
            let dst_off = ((yu + row) * dim + xu) * 4;
            self.atlas_cpu_bgra[dst_off..dst_off + pwu * 4]
                .copy_from_slice(&raster.premul_bgra[src_off..src_off + pwu * 4]);
        }
        let tile = AtlasTile {
            padded_x: x,
            padded_y: y,
            padded_w: pw,
            padded_h: ph,
            bearing_x: raster.bearing_x,
            bearing_y: raster.bearing_y,
        };
        self.atlas_tiles.push((spec.clone(), tile));
        self.atlas_dirty = true;
        Some(tile)
    }

    fn alloc_atlas_slot(&mut self, w: u16, h: u16) -> Option<(u16, u16)> {
        let dim = self.atlas_dim;
        for shelf in &mut self.atlas_shelves {
            if h <= shelf.height && u32::from(shelf.cursor_x) + u32::from(w) <= dim {
                let x = shelf.cursor_x;
                let y = shelf.y;
                shelf.cursor_x += w;
                return Some((x, y));
            }
        }
        if u32::from(self.atlas_next_y) + u32::from(h) > dim || u32::from(w) > dim {
            return None;
        }
        let y = self.atlas_next_y;
        self.atlas_next_y += h;
        self.atlas_shelves.push(AtlasShelf {
            y,
            height: h,
            cursor_x: w,
        });
        Some((0, y))
    }

    fn ensure_atlas_swapchain(&mut self, device: &Dx12Device, dcomp: &DCompWindowState) -> bool {
        let dim = self.atlas_dim.max(INITIAL_ATLAS_DIM);
        let need_create = self.atlas_surface.is_none();
        let need_resize = self
            .atlas_config
            .as_ref()
            .is_some_and(|c| c.width != dim || c.height != dim);

        if need_create {
            let cfg = SurfaceConfig {
                buffer_count: 2,
                alpha_mode: SurfaceAlphaMode::PreMultiplied,
                ..SurfaceConfig::legacy_srgb8(dim, dim)
            };
            let Ok(surface) = Dx12Surface::create_for_composition_discard(device, cfg) else {
                return false;
            };
            // 先挂接至 `DCompWindowState` 根视觉下的 0×0 锚点视觉并 `Commit`，确保在首次 `Present1`
            // 之前该合成交换链已绑定至活动 `IDCompositionTarget`，绝不触发无头 WARP 队列挂死。
            if dcomp
                .set_offload_atlas_anchor(Some(surface.raw_swap_chain()))
                .is_err()
                || dcomp.commit().is_err()
            {
                let _ = dcomp.set_offload_atlas_anchor(None);
                return false;
            }
            self.atlas_surface = Some(surface);
            self.atlas_config = Some(cfg);
            self.atlas_dirty = true;
        } else if need_resize {
            // 扩容解绑前先排空 GPU 命令队列，避免在途图集翻转包在解绑后孤立。
            if let Some(surface) = self.atlas_surface.as_ref() {
                surface.drain_gpu_queue(5_000);
            }
            for layer in &self.active_layers {
                layer.detach_content();
            }
            let _ = dcomp.set_offload_atlas_anchor(None);
            let _ = dcomp.commit();
            if let (Some(surface), Some(cfg)) =
                (self.atlas_surface.as_mut(), self.atlas_config.as_mut())
            {
                cfg.width = dim;
                cfg.height = dim;
                if surface.configure(device, *cfg).is_err()
                    || dcomp
                        .set_offload_atlas_anchor(Some(surface.raw_swap_chain()))
                        .is_err()
                    || dcomp.commit().is_err()
                {
                    self.drop_atlas_swapchain(Some(dcomp));
                    return false;
                }
                self.atlas_dirty = true;
            }
        }

        if !self.atlas_dirty {
            return self.atlas_surface.is_some();
        }
        let mut reconfigured = false;
        let frame = loop {
            let outcome = {
                let Some(surface) = self.atlas_surface.as_mut() else {
                    return false;
                };
                surface.acquire_next_frame()
            };
            match outcome {
                AcquireOutcome::Ok(f) | AcquireOutcome::Suboptimal(f) => break f,
                AcquireOutcome::Outdated if !reconfigured => {
                    if let Some(surface) = self.atlas_surface.as_ref() {
                        surface.drain_gpu_queue(5_000);
                    }
                    for layer in &self.active_layers {
                        layer.detach_content();
                    }
                    let _ = dcomp.set_offload_atlas_anchor(None);
                    let _ = dcomp.commit();
                    let ok = if let (Some(surface), Some(cfg)) =
                        (self.atlas_surface.as_mut(), self.atlas_config.as_ref())
                    {
                        surface.configure(device, *cfg).is_ok()
                            && dcomp
                                .set_offload_atlas_anchor(Some(surface.raw_swap_chain()))
                                .is_ok()
                            && dcomp.commit().is_ok()
                    } else {
                        false
                    };
                    if !ok {
                        self.drop_atlas_swapchain(Some(dcomp));
                        return false;
                    }
                    reconfigured = true;
                }
                _ => {
                    self.drop_atlas_swapchain(Some(dcomp));
                    return false;
                }
            }
        };
        let Some(surface) = self.atlas_surface.as_mut() else {
            return false;
        };
        let (tex, _) = surface.frame_handles(&frame);
        if device
            .write_texture_region(
                TextureCopyOrigin {
                    texture: tex,
                    mip_level: 0,
                    origin: Origin3d::ZERO,
                },
                &self.atlas_cpu_bgra,
                TextureDataLayout {
                    offset: 0,
                    bytes_per_row: dim * 4,
                    rows_per_image: Some(dim),
                },
                Extent3d::d2(dim, dim),
            )
            .is_err()
        {
            drop(frame);
            self.drop_atlas_swapchain(Some(dcomp));
            return false;
        }
        // `Dx12Surface::present_full` 自动冲刷 `pending_uploads` 并将后备缓冲切回 `PRESENT` 后执行 `Present1`。
        match surface.present_full(frame, 0) {
            Ok(PresentOutcome::Presented) => true,
            Ok(PresentOutcome::Deferred) => {
                self.atlas_dirty = true;
                false
            }
            Err(_) => {
                self.drop_atlas_swapchain(Some(dcomp));
                false
            }
        }
    }

    fn drop_atlas_swapchain(&mut self, dcomp: Option<&DCompWindowState>) {
        if let Some(surface) = self.atlas_surface.as_ref() {
            surface.drain_gpu_queue(5_000);
        }
        for layer in &self.active_layers {
            layer.detach_content();
        }
        if let Some(dc) = dcomp {
            let _ = dc.set_offload_atlas_anchor(None);
            let _ = dc.commit();
        }
        self.atlas_surface = None;
        self.atlas_config = None;
        self.atlas_dirty = true;
    }
}

impl Drop for CompositorOffloadHost {
    fn drop(&mut self) {
        for layer in &self.active_layers {
            layer.detach_content();
        }
        self.active_layers.clear();
        self.atlas_surface = None;
    }
}

/// 精灵视觉在 DirectComposition 中的位移与图集局部旋转中心（物理像素）。
///
/// `IDCompositionVisual` 对 2D 点的求值顺序为先在视觉局部空间裁剪并应用 `SetTransform`，
/// 再叠加 `SetOffsetX`/`SetOffsetY` 平移到父视觉坐标系（`p_parent = Offset + Transform(p_local)`）。
/// 旋转中心必须取窗口物理枢轴扣回视觉偏移后的局部坐标 `pivot_phys - offset_px`，
/// 保证图标在任意屏幕坐标、图集瓦片槽位与 `transform-origin` 下均严格绕世界枢轴原地旋转。
#[derive(Clone, Copy, Debug, PartialEq)]
struct SpriteTransformGeometry {
    offset_px: (f32, f32),
    local_pivot_px: (f32, f32),
}

fn compute_sprite_geometry_px(
    layer: &CompositorOffloadLayer,
    tile: AtlasTile,
) -> SpriteTransformGeometry {
    compute_sprite_geometry_from_points(
        layer.icon_origin_world,
        layer.pivot_world,
        layer.dpi_scale,
        tile,
    )
}

fn compute_sprite_geometry_from_points(
    icon_origin_world: zenui_render::Point,
    pivot_world: zenui_render::Point,
    dpi_scale: f32,
    tile: AtlasTile,
) -> SpriteTransformGeometry {
    let origin_x = icon_origin_world.x * dpi_scale + (f32::from(tile.bearing_x) - 1.0);
    let origin_y = icon_origin_world.y * dpi_scale + (f32::from(tile.bearing_y) - 1.0);
    let ox = origin_x - f32::from(tile.padded_x);
    let oy = origin_y - f32::from(tile.padded_y);
    let px = pivot_world.x * dpi_scale;
    let py = pivot_world.y * dpi_scale;
    SpriteTransformGeometry {
        offset_px: (ox, oy),
        local_pivot_px: (px - ox, py - oy),
    }
}

/// 单源将 [`SpriteTransformGeometry`] 的视觉位移与图集局部旋转中心写入 DComp COM 对象，
/// 供初次构图（`build_or_update_layer`）与原位更新（`try_update_in_place`）共用。
fn apply_sprite_geometry(
    sprite_visual: &IDCompositionVisual,
    rotate_transform: &IDCompositionRotateTransform,
    geom: SpriteTransformGeometry,
) -> windows_core::Result<()> {
    // 安全：`sprite_visual` 与 `rotate_transform` 均由当前窗口的 `IDCompositionDevice` 在 UI 线程创建并持有。
    unsafe {
        sprite_visual
            .SetOffsetX2(geom.offset_px.0)
            .and_then(|()| sprite_visual.SetOffsetY2(geom.offset_px.1))
            .and_then(|()| rotate_transform.SetCenterX2(geom.local_pivot_px.0))
            .and_then(|()| rotate_transform.SetCenterY2(geom.local_pivot_px.1))
    }
}

fn query_frame_stats_guarded(
    dcomp: &DCompWindowState,
    straddle_guard: bool,
) -> Option<DCOMPOSITION_FRAME_STATISTICS> {
    let mut stats = dcomp.frame_statistics()?;
    if straddle_guard && stats.timeFrequency > 0 {
        let guard_ticks =
            (stats.timeFrequency * VBLANK_STRADDLE_GUARD_NUM) / VBLANK_STRADDLE_GUARD_DEN;
        if stats.nextEstimatedFrameTime - stats.currentTime < guard_ticks {
            // 安全：距下一 DWM 合成锁存不足 0.6ms 时等待一次回扫，确保挂载/卸载落在完整 VBlank 周期内。
            unsafe {
                let _ = DwmFlush();
            }
            stats = dcomp.frame_statistics()?;
        }
    }
    Some(stats)
}

fn create_spin_animation(
    device: &IDCompositionDevice,
    stats: &DCOMPOSITION_FRAME_STATISTICS,
    start_deg: f32,
    deg_per_sec: f32,
    period_sec: f64,
) -> Result<IDCompositionAnimation, ()> {
    let clock = zenui_render::NativeVisualClockEpoch {
        time_frequency: stats.timeFrequency,
        current_time: stats.currentTime,
        next_estimated_frame_time: stats.nextEstimatedFrameTime,
    };
    let (angle_at_begin, _) = zenui_render::evaluate_spin_angle_at_clock(
        start_deg,
        deg_per_sec,
        period_sec,
        clock,
        stats.nextEstimatedFrameTime,
    );
    // 安全：`device` 为本窗口持有的有效 COM 对象，在 UI 线程配置线性循环旋转曲线。
    unsafe {
        let anim = device.CreateAnimation().map_err(|_| ())?;
        anim.SetAbsoluteBeginTime(stats.nextEstimatedFrameTime)
            .and_then(|()| anim.AddCubic(0.0, angle_at_begin, deg_per_sec, 0.0, 0.0))
            .and_then(|()| anim.AddRepeat(period_sec, period_sec))
            .map_err(|_| ())?;
        Ok(anim)
    }
}

fn apply_rect_clip(
    clip_com: &IDCompositionRectangleClip,
    clip: &CompositorClip,
    dpi_scale: f32,
) -> windows_core::Result<()> {
    let left = clip.rect_world.x * dpi_scale;
    let top = clip.rect_world.y * dpi_scale;
    let right = clip.rect_world.right() * dpi_scale;
    let bottom = clip.rect_world.bottom() * dpi_scale;
    let r = clip.radii.map(|v| v * dpi_scale);
    // 安全：`clip_com` 为当前窗口 `IDCompositionDevice` 创建的有效 COM 对象。
    unsafe {
        clip_com
            .SetLeft2(left)
            .and_then(|()| clip_com.SetTop2(top))
            .and_then(|()| clip_com.SetRight2(right))
            .and_then(|()| clip_com.SetBottom2(bottom))
            .and_then(|()| clip_com.SetTopLeftRadiusX2(r[0]))
            .and_then(|()| clip_com.SetTopLeftRadiusY2(r[0]))
            .and_then(|()| clip_com.SetTopRightRadiusX2(r[1]))
            .and_then(|()| clip_com.SetTopRightRadiusY2(r[1]))
            .and_then(|()| clip_com.SetBottomRightRadiusX2(r[2]))
            .and_then(|()| clip_com.SetBottomRightRadiusY2(r[2]))
            .and_then(|()| clip_com.SetBottomLeftRadiusX2(r[3]))
            .and_then(|()| clip_com.SetBottomLeftRadiusY2(r[3]))
    }
}

fn layer_phase_deg(
    start_deg: f32,
    deg_per_sec: f32,
    period_sec: f64,
    sample_time_ms: f64,
    epoch_start_ms: f64,
) -> f32 {
    let rate_f64 = if period_sec > 0.0 {
        let sign = if deg_per_sec < 0.0 { -1.0 } else { 1.0 };
        sign * (360.0 / period_sec)
    } else {
        f64::from(deg_per_sec)
    };
    let elapsed_sec = (sample_time_ms - epoch_start_ms) / 1000.0;
    (f64::from(start_deg) - rate_f64 * elapsed_sec).rem_euclid(360.0) as f32
}

fn circular_angle_diff_deg(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

#[allow(clippy::too_many_arguments)]
fn animation_identity_matches(
    cur_epoch_ms: f64,
    cur_phase_deg: f32,
    cur_deg_per_sec: f32,
    cur_period_sec: f64,
    want_epoch_ms: f64,
    want_phase_deg: f32,
    want_deg_per_sec: f32,
    want_period_sec: f64,
) -> bool {
    (cur_epoch_ms - want_epoch_ms).abs() <= 0.5
        && circular_angle_diff_deg(cur_phase_deg, want_phase_deg) <= 0.1
        && (cur_deg_per_sec - want_deg_per_sec).abs() <= 1e-3
        && (cur_period_sec - want_period_sec).abs() <= 1e-6
}

fn build_or_update_layer(
    device: &IDCompositionDevice,
    swap_chain: &IDXGISwapChain3,
    layer: &CompositorOffloadLayer,
    tile: AtlasTile,
    stats: &DCOMPOSITION_FRAME_STATISTICS,
    reusable: Option<ActiveOffloadLayer>,
) -> Result<ActiveOffloadLayer, ()> {
    let CompositorAnimation::LinearInfiniteRotate {
        start_deg,
        deg_per_sec,
        period_sec,
    } = layer.animation;
    let want_phase = layer_phase_deg(
        start_deg,
        deg_per_sec,
        period_sec,
        layer.sample_time_ms,
        layer.epoch_start_ms,
    );
    let geom = compute_sprite_geometry_px(layer, tile);

    let anim = match reusable {
        Some(prev)
            if animation_identity_matches(
                prev.epoch_start_ms,
                prev.phase_deg,
                prev.deg_per_sec,
                prev.period_sec,
                layer.epoch_start_ms,
                want_phase,
                deg_per_sec,
                period_sec,
            ) =>
        {
            prev.detach_content();
            prev._animation
        }
        Some(prev) => {
            prev.detach_content();
            create_spin_animation(device, stats, start_deg, deg_per_sec, period_sec)?
        }
        None => create_spin_animation(device, stats, start_deg, deg_per_sec, period_sec)?,
    };

    // 安全：`device` 与 `swap_chain` 在调用期间有效；按 `Content -> Clip -> Transform(局部枢轴) -> Offset`
    // 求值序配置精灵视觉，并将祖先裁剪挂载到外层未旋转 `clip_chain_visuals` 链上。
    unsafe {
        let sprite_visual = device.CreateVisual().map_err(|_| ())?;
        let sprite_clip = device.CreateRectangleClip().map_err(|_| ())?;
        let rotate_transform = device.CreateRotateTransform().map_err(|_| ())?;

        sprite_clip
            .SetLeft2(f32::from(tile.padded_x))
            .and_then(|()| sprite_clip.SetTop2(f32::from(tile.padded_y)))
            .and_then(|()| sprite_clip.SetRight2(f32::from(tile.padded_x + tile.padded_w)))
            .and_then(|()| sprite_clip.SetBottom2(f32::from(tile.padded_y + tile.padded_h)))
            .map_err(|_| ())?;

        rotate_transform.SetAngle(&anim).map_err(|_| ())?;

        apply_sprite_geometry(&sprite_visual, &rotate_transform, geom).map_err(|_| ())?;

        sprite_visual
            .SetContent(swap_chain)
            .and_then(|()| sprite_visual.SetClip(&sprite_clip))
            .and_then(|()| sprite_visual.SetTransform(&rotate_transform))
            .and_then(|()| {
                sprite_visual
                    .SetBitmapInterpolationMode(DCOMPOSITION_BITMAP_INTERPOLATION_MODE_LINEAR)
            })
            .and_then(|()| sprite_visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_SOFT))
            .map_err(|_| ())?;

        let mut clip_chain_visuals = Vec::with_capacity(layer.clip_chain.len());
        for clip_desc in layer.clip_chain.iter() {
            let cv = device.CreateVisual().map_err(|_| ())?;
            let cc = device.CreateRectangleClip().map_err(|_| ())?;
            apply_rect_clip(&cc, clip_desc, layer.dpi_scale).map_err(|_| ())?;
            cv.SetClip(&cc).map_err(|_| ())?;
            clip_chain_visuals.push((cv, cc));
        }

        // 串联裁剪链：`clip_0 -> clip_1 -> ... -> sprite_visual`。
        for pair in clip_chain_visuals.windows(2) {
            pair[0]
                .0
                .AddVisual(&pair[1].0, false, None::<&IDCompositionVisual>)
                .map_err(|_| ())?;
        }
        if let Some((innermost, _)) = clip_chain_visuals.last() {
            innermost
                .AddVisual(&sprite_visual, false, None::<&IDCompositionVisual>)
                .map_err(|_| ())?;
        }

        Ok(ActiveOffloadLayer {
            id: layer.id,
            item_index: layer.item_index,
            sprite: layer.sprite.clone(),
            tile,
            epoch_start_ms: layer.epoch_start_ms,
            phase_deg: want_phase,
            deg_per_sec,
            period_sec,
            offset_px: geom.offset_px,
            local_pivot_px: geom.local_pivot_px,
            clip_chain: layer.clip_chain.to_vec(),
            _animation: anim,
            rotate_transform,
            _sprite_clip: sprite_clip,
            sprite_visual,
            clip_chain_visuals,
        })
    }
}

/// 按已提交场景的剩余 CPU 动画需求与平滑滚动追踪器安排或撤销下一帧。
///
/// 当窗口全部活动动画均由 DirectComposition 离载（或完全离屏裁剪）覆盖时，
/// 撤销 `VBlankPacer` 与 `WM_TIMER` 使 UI 线程以 0% CPU 休眠于 `GetMessageW`，
/// 同时保持 `window.motion_clock` 锚定以便后续用户事件唤醒时无缝同步场景时钟。
pub(in crate::host) fn schedule_motion_frame(host: &mut Host, window: &mut WindowHost) {
    let scene_delay = window
        .scene
        .as_ref()
        .and_then(|scene| scene.cpu_frame_delay(window.offload.realized_ids()));
    let keep_clock_for_offload = window.scene.as_ref().is_some_and(Scene::is_animating);
    schedule_motion_frame_for(host, window, scene_delay, keep_clock_for_offload);
}

pub(in crate::host) fn schedule_motion_frame_for(
    host: &mut Host,
    window: &mut WindowHost,
    scene_delay: Option<Duration>,
    keep_clock_for_offload: bool,
) {
    let can_animate = !window.close_requested
        && window.enabled
        && host.runtime.window_visible(window.ctx)
        && host.runtime.window_accepts_input(window.ctx);
    let smooth_delay = window.smooth_scroll.frame_delay();
    let delay = if can_animate {
        match (scene_delay, smooth_delay) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    } else {
        None
    };
    let Some(delay) = delay else {
        if let Some(timer) = window.motion_timer.take() {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(window.hwnd()), timer);
            }
        }
        window.vblank_active = false;
        if !keep_clock_for_offload || !can_animate {
            window.motion_clock = None;
        }
        host.sync_vblank_state();
        return;
    };
    // 模态拖拽缩放期间暂停独立 VBlank / `WM_TIMER` 节拍，避免与 `WM_NCCALCSIZE` 抢帧；
    // 保留 `window.motion_clock`，使动画在缩放帧内平滑推进，并在 `WM_EXITSIZEMOVE` 恢复节拍。
    if window.in_size_move {
        if let Some(timer) = window.motion_timer.take() {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(window.hwnd()), timer);
            }
        }
        window.vblank_active = false;
        host.sync_vblank_state();
        return;
    }
    if host.show_windows
        && window.native.shown
        && delay <= Duration::from_millis(20)
        && host.vblank.set_active(true)
    {
        if let Some(timer) = window.motion_timer.take() {
            // 安全：定时器属于本窗口；重复销毁安全。
            unsafe {
                let _ = KillTimer(Some(window.hwnd()), timer);
            }
        }
        window.vblank_active = true;
        return;
    }
    window.vblank_active = false;
    host.sync_vblank_state();
    let millis = u32::try_from(delay.as_millis()).unwrap_or(u32::MAX).max(1);
    // 安全：HWND 在窗口条目析构前有效；同一 id 重复设置替换现有定时器。
    let timer = unsafe { SetTimer(Some(window.hwnd()), MOTION_TIMER, millis, None) };
    if timer == 0 {
        window.motion_timer = None;
        if !keep_clock_for_offload {
            window.motion_clock = None;
        }
        return;
    }
    window.motion_timer = Some(timer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phase_identity_detects_static_base_rotation_and_handles_wrap_around() {
        let p0 = layer_phase_deg(0.0, 360.0, 1.0, 0.0, 0.0);
        let p_later_same = layer_phase_deg(90.0, 360.0, 1.0, 250.0, 0.0);
        assert!(animation_identity_matches(
            0.0,
            p0,
            360.0,
            1.0,
            0.0,
            p_later_same,
            360.0,
            1.0
        ));

        // 对同一旋转图标叠加上静态 `rotate-90` 时，`epoch_start_ms`/`deg_per_sec`/`period_sec`
        // 均未变化，但相位偏移 90° 必须触发动画重建。
        let p_rotated_90 = layer_phase_deg(180.0, 360.0, 1.0, 250.0, 0.0);
        assert!(!animation_identity_matches(
            0.0,
            p0,
            360.0,
            1.0,
            0.0,
            p_rotated_90,
            360.0,
            1.0
        ));

        // 非二进制精确周期（如 0.7s）长时运行（10 小时）亦无 f32 角速度累积漂移。
        let period = 0.7_f64;
        let rate_f32 = (360.0 / period) as f32;
        let t_10h_ms = 36_000_000.0_f64;
        let start_at_10h = ((360.0 / period) * (t_10h_ms / 1000.0)).rem_euclid(360.0) as f32;
        let p_long_0 = layer_phase_deg(0.0, rate_f32, period, 0.0, 0.0);
        let p_long_10h = layer_phase_deg(start_at_10h, rate_f32, period, t_10h_ms, 0.0);
        assert!(animation_identity_matches(
            0.0, p_long_0, rate_f32, period, 0.0, p_long_10h, rate_f32, period
        ));

        // 0° / 359.95° 跨圆周零点边界保持等价。
        assert!(circular_angle_diff_deg(359.95, 0.02) <= 0.1);
        assert!(animation_identity_matches(
            0.0, 359.95, 360.0, 1.0, 0.0, 0.02, 360.0, 1.0
        ));
    }

    #[test]
    fn sprite_geometry_uses_local_atlas_pivot_invariant_across_angles_dpi_and_scroll() {
        use zenui_render::{ICON_DESIGN_SIZE, Point};

        let cases = [
            // (icon_origin_world, pivot_world, icon_size, dpi_scale, tile)
            (
                Point::new(291.0, 204.0),
                Point::new(297.0, 210.0),
                12.0_f32,
                1.5_f32,
                AtlasTile {
                    padded_x: 0,
                    padded_y: 0,
                    padded_w: 22,
                    padded_h: 22,
                    bearing_x: -1,
                    bearing_y: -1,
                },
            ),
            (
                Point::new(368.5, 204.0),
                Point::new(376.5, 212.0),
                16.0_f32,
                1.5_f32,
                AtlasTile {
                    padded_x: 28,
                    padded_y: 22,
                    padded_w: 28,
                    padded_h: 28,
                    bearing_x: -1,
                    bearing_y: -2,
                },
            ),
            // 偏心 `transform-origin`（例如带 `padding-left` 或显式 `transform-origin: 20% 80%`）
            (
                Point::new(500.0, 240.0),
                Point::new(504.8, 259.2),
                24.0_f32,
                2.0_f32,
                AtlasTile {
                    padded_x: 40,
                    padded_y: 50,
                    padded_w: 54,
                    padded_h: 54,
                    bearing_x: -2,
                    bearing_y: -2,
                },
            ),
            // 1.0x DPI、靠近左上角且落在非零图集槽位（触发负 `offset_px`）+ 正向 `bearing_x/y`
            (
                Point::new(6.0, 8.0),
                Point::new(14.0, 16.0),
                16.0_f32,
                1.0_f32,
                AtlasTile {
                    padded_x: 40,
                    padded_y: 60,
                    padded_w: 18,
                    padded_h: 18,
                    bearing_x: 2,
                    bearing_y: 3,
                },
            ),
            // 极端盒外枢轴（`local_pivot_px.0 < 0`）+ 负 `offset_px.1`
            (
                Point::new(120.0, 10.0),
                Point::new(90.0, 22.0),
                16.0_f32,
                1.0_f32,
                AtlasTile {
                    padded_x: 10,
                    padded_y: 50,
                    padded_w: 20,
                    padded_h: 20,
                    bearing_x: -1,
                    bearing_y: -1,
                },
            ),
        ];

        // 显式校验用例矩阵覆盖负 `offset_px` 与负 `local_pivot_px` 边界。
        let neg_off =
            compute_sprite_geometry_from_points(cases[3].0, cases[3].1, cases[3].3, cases[3].4);
        assert!(neg_off.offset_px.0 < 0.0 && neg_off.offset_px.1 < 0.0);
        let neg_piv =
            compute_sprite_geometry_from_points(cases[4].0, cases[4].1, cases[4].3, cases[4].4);
        assert!(neg_piv.local_pivot_px.0 < 0.0 && neg_piv.offset_px.1 < 0.0);

        for (icon_origin_world, pivot_world, icon_size, dpi_scale, tile) in cases {
            let geom = compute_sprite_geometry_from_points(
                icon_origin_world,
                pivot_world,
                dpi_scale,
                tile,
            );
            let pivot_phys = (pivot_world.x * dpi_scale, pivot_world.y * dpi_scale);
            // 不变量 1：`offset_px + local_pivot_px == pivot_phys`。
            assert!((geom.offset_px.0 + geom.local_pivot_px.0 - pivot_phys.0).abs() < 1e-4);
            assert!((geom.offset_px.1 + geom.local_pivot_px.1 - pivot_phys.1).abs() < 1e-4);

            // 不变量 2：模拟 DComp 真实求值 `p_parent = Offset + Center + R(θ)*(p_atlas - Center)`，
            // 对任意设计空间采样点与全圆周角度，必须与 `emit_icon_sprite` 绕 `pivot_phys` 旋转严格等价。
            let design_to_phys = (icon_size / ICON_DESIGN_SIZE) * dpi_scale;
            let sample_design_points =
                [(12.0_f32, 12.0_f32), (21.0, 12.0), (3.0, 12.0), (12.0, 3.0)];
            for &(dx, dy) in &sample_design_points {
                let p_atlas_x = f32::from(tile.padded_x) + 1.0 + dx * design_to_phys
                    - f32::from(tile.bearing_x);
                let p_atlas_y = f32::from(tile.padded_y) + 1.0 + dy * design_to_phys
                    - f32::from(tile.bearing_y);
                let unrot_x = icon_origin_world.x * dpi_scale + dx * design_to_phys;
                let unrot_y = icon_origin_world.y * dpi_scale + dy * design_to_phys;
                for deg in [0.0_f32, 20.0, 45.0, 90.0, 180.0, 270.0] {
                    let (s, c) = deg.to_radians().sin_cos();
                    // DComp: Offset + Rotate(p_atlas, local_pivot_px, deg)
                    let lx = p_atlas_x - geom.local_pivot_px.0;
                    let ly = p_atlas_y - geom.local_pivot_px.1;
                    let dcomp_x = geom.offset_px.0 + geom.local_pivot_px.0 + lx * c - ly * s;
                    let dcomp_y = geom.offset_px.1 + geom.local_pivot_px.1 + lx * s + ly * c;
                    // 期望世界物理位置：Rotate(unrot, pivot_phys, deg)
                    let wx = unrot_x - pivot_phys.0;
                    let wy = unrot_y - pivot_phys.1;
                    let want_x = pivot_phys.0 + wx * c - wy * s;
                    let want_y = pivot_phys.1 + wx * s + wy * c;
                    assert!(
                        (dcomp_x - want_x).abs() < 1e-3 && (dcomp_y - want_y).abs() < 1e-3,
                        "mismatch at deg={deg}: dcomp=({dcomp_x},{dcomp_y}) want=({want_x},{want_y})"
                    );
                }
            }

            // 不变量 3：纯滚动平移后 `offset_px` 随世界位移变化，`local_pivot_px` 保持严格不变。
            let scrolled_geom = compute_sprite_geometry_from_points(
                Point::new(icon_origin_world.x, icon_origin_world.y - 80.0),
                Point::new(pivot_world.x, pivot_world.y - 80.0),
                dpi_scale,
                tile,
            );
            assert!((scrolled_geom.offset_px.0 - geom.offset_px.0).abs() < 1e-4);
            assert!(
                (scrolled_geom.offset_px.1 - (geom.offset_px.1 - 80.0 * dpi_scale)).abs() < 1e-3
            );
            assert!((scrolled_geom.local_pivot_px.0 - geom.local_pivot_px.0).abs() < 1e-3);
            assert!((scrolled_geom.local_pivot_px.1 - geom.local_pivot_px.1).abs() < 1e-3);
        }
    }

    #[test]
    fn spin_animation_clock_anchor_matches_native_visual_plan_evaluator() {
        let stats = DCOMPOSITION_FRAME_STATISTICS {
            lastFrameTime: 99_900_000,
            currentCompositionRate: Default::default(),
            currentTime: 100_000_000,
            timeFrequency: 10_000_000,
            nextEstimatedFrameTime: 100_125_000,
        };
        let clock = zenui_render::NativeVisualClockEpoch {
            time_frequency: stats.timeFrequency,
            current_time: stats.currentTime,
            next_estimated_frame_time: stats.nextEstimatedFrameTime,
        };
        let (anchor_deg, at_half) = zenui_render::evaluate_spin_angle_at_clock(
            15.0,
            360.0,
            1.0,
            clock,
            stats.nextEstimatedFrameTime + 5_000_000,
        );
        // 前瞻 12.5ms -> +4.5° (19.5°)；锚定后 0.5s -> +180° (199.5°)。
        assert!((anchor_deg - 19.5).abs() < 1e-4);
        assert!((at_half - 199.5).abs() < 1e-4);
    }
}
