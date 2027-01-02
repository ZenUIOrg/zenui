//! 设备、交换链与呈现。
//!
//! 负责原生 `zenui-dx12` 设备与 DirectComposition `FLIP_SEQUENTIAL` 交换链的创建、
//! 设备丢失后的异步监测与有界重建、精确 `R_cur` 局部呈现、离屏读回，以及场景构建入口。
//! 丢失回调只置位信号并投递合并消息，恢复在 UI 线程按代际与丢失序号推进。

pub(super) mod color_track;
#[cfg(test)]
mod d3d12_aot_pso_tests;
pub(super) mod dcomp;
mod loss;
pub(super) mod offload;

pub(super) use color_track::{resolve_window_surface_config, transfer_persistent_to_swapchain};
pub(super) use dcomp::{
    DCompWindowState, StagedResizeFrame, StagedWindowPresentation, SurfaceInitError, bucket_512,
    create_window_surfaces, sync_backdrop_surface,
};
pub(super) use loss::{
    DeviceLossSignal, LossPhase, MAX_RECOVERY_ATTEMPTS, install_loss_callback, request_dx12_device,
    spawn_dx12_device_init,
};
pub use loss::{DeviceLostError, GpuAdapterInfo};
pub(in crate::host) use offload::schedule_motion_frame;
pub(super) use offload::{CompositorOffloadHost, schedule_motion_frame_for};

use zenui_dx12::{
    CompositorClockMode, Dx12Device, Dx12Surface, Dx12SurfaceFrame, PresentOutcome, PresentPlan,
};
use zenui_gpu::{
    AcquireOutcome, Extent3d, GpuError, RectU32, RenderDevice, RenderSurface, TextureDescriptor,
    TextureFormat, TextureUsages, TextureViewDescriptor,
};

use super::*;

use crate::host::accessibility::commit_scene;
use crate::host::ime::focused_composition;
use crate::host::input::refresh_interaction_paths;
use crate::host::scroll::{
    PendingRowWindows, adopt_container_offsets, adopt_scroll_offset, apply_smooth_scroll_updates,
    pending_row_windows,
};
use crate::host::window::host_window_ex_style;

/// 请求下一条宿主回合重绘；事实处理器不能在渲染中递归构建下一帧。
pub(in crate::host) fn request_repaint(window: &WindowHost) {
    // 安全：HWND 由窗口条目持有；只标记更新区域，不直接重入渲染。
    unsafe {
        let _ = InvalidateRect(Some(window.hwnd()), None, false);
    }
}

impl Host {
    /// 当前 device 使用的适配器；用于日志、验收记录与设备丢失诊断。
    ///
    /// `fallback` 表示软件回退（WARP）；该信息不参与渲染能力协商。
    pub fn adapter_info(&self) -> GpuAdapterInfo {
        self.device.adapter_info().clone()
    }

    /// 宿主当前使用的合成器时钟模式（Win11 动态加载 `DCompositionWaitForCompositorClock` 或 Win10 后台 `DwmFlush`）。
    #[must_use]
    pub const fn compositor_clock_mode(&self) -> CompositorClockMode {
        self.clock_mode
    }

    /// 处理设备丢失消息；代际不匹配、信号已被呈现清除或同丢失序号处于 `AwaitingPresent` 时忽略该消息，
    /// 但仍在等待重建时补发一条已发布代际的恢复消息。
    pub(super) fn handle_device_loss(&mut self, wparam: WPARAM) {
        self.loss.observed();
        let generation = wparam.0 as u64;
        if generation != self.device_generation {
            // 丢弃的 staging 设备或旧设备的迟到消息可能先占住合并标志，把失败
            // 尝试的重试挡掉；仍在等待重建时补发一条已发布代际的消息。
            if self.loss_phase == LossPhase::Pending && self.loss.is_lost() {
                self.loss.post_from_host(self.device_generation);
            }
            return;
        }
        if !self.loss.is_lost()
            || (self.loss_phase == LossPhase::AwaitingPresent
                && self.loss.epoch() == self.loss_epoch)
        {
            return;
        }
        self.loss_phase = LossPhase::Pending;
        // 可重试的失败已经排入恢复消息；只有锁存的终止错误进入消息循环。
        if let Err(error) = self.recover_device()
            && self.latched_loss.is_some()
        {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 按逻辑尺寸调整指定窗口的客户区并立即重绘；供嵌入方与测试使用。
    ///
    /// 与 `WM_SIZE` 一样结束环境偏好留下的行窗口 defer：视口高度已经变化，
    /// 随后的重绘按新几何重新挂载窗口化 `For` 的行。`SetWindowPos` 在禁止
    /// 路由的作用域内执行，嵌套的 `WM_SIZE` 不会到达窗口过程，因此这里显式
    /// 记录几何变化。客户区没有实际变化的同尺寸调用不算几何变化：defer 与
    /// 已挂载行窗口保持，直到真正的滚动、尺寸或结构变化。
    ///
    /// # Errors
    ///
    /// 窗口尺寸调整失败时返回 [`HostError::Window`]；随后的重绘可能返回
    /// surface 或渲染错误。
    pub fn resize(
        &mut self,
        key: &str,
        logical_width: u32,
        logical_height: u32,
    ) -> Result<(), HostError> {
        let hwnd = self
            .hwnd(key)
            .ok_or_else(|| HostError::UnknownWindow(key.to_owned()))?;
        let key = self
            .key_for(hwnd)
            .expect("the HWND belongs to a live window");
        // 调整前的客户区；只有实际变化才结束偏好 defer。
        let previous_client = client_size(hwnd)?;
        // 安全：HWND 在窗口条目析构前有效。
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        let dpi = dpi.max(96);
        let scale = dpi as f32 / 96.0;
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: (logical_width as f32 * scale) as i32,
            bottom: (logical_height as f32 * scale) as i32,
        };
        // 菜单栏属于非客户区；与 WM_GETDPISCALEDSIZE 使用同一个原生查询。
        // 安全：hwnd 属于本窗口条目。
        let has_menu = !unsafe { GetMenu(hwnd) }.is_invalid();
        // 安全：rect 由本地值初始化；按窗口 DPI 计算含菜单栏的非客户区。
        unsafe {
            AdjustWindowRectExForDpi(
                &mut rect,
                WS_OVERLAPPEDWINDOW,
                has_menu,
                host_window_ex_style(has_menu),
                dpi,
            )
        }
        .map_err(|error| HostError::Window(error.to_string()))?;
        let physical_width = rect.right - rect.left;
        let physical_height = rect.bottom - rect.top;
        // 只调整窗口尺寸，位置与 Z 序不变。WM_SIZE 会同步进入窗口过程；
        // 调整期间禁止路由，避免重入正在借出的宿主。
        self.without_routing(None, |_| unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                physical_width,
                physical_height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        })
        .map_err(|error| HostError::Window(error.to_string()))?;
        // 消息路由被抑制，`SetWindowPos` 同步送出的 `WM_SIZE` 没有经过
        // 窗口过程；与窗口过程里的尺寸处理一致，客户区确实变化时显式结束
        // 偏好 defer，下面的重绘就会按新视口高度重算挂载窗口。同尺寸调用
        // 保持 defer 与已挂载行，避免一次空调整卸载行并丢弃本地编辑状态。
        if client_size(hwnd)? != previous_client {
            self.note_window_geometry_changed(hwnd);
        }
        self.render_key(key)
    }

    /// 呈现所有可见窗口；每个窗口构建自己的场景，共享 device/queue/renderer。
    ///
    /// # Errors
    ///
    /// 任一窗口的 surface、场景或绘制失败时返回对应错误。
    pub fn render(&mut self) -> Result<(), HostError> {
        self.reject_latched_loss()?;
        // 直接驱动 runtime 的调用方（例如测试）不会经过窗口过程；在绘制前
        // 结算上一回合排队的引用滚动请求。
        self.drain_scroll_requests();
        for key in self.windows.keys().copied().collect::<Vec<_>>() {
            self.render_key(key)?;
        }
        Ok(())
    }

    pub(super) fn render_key(&mut self, key: &'static str) -> Result<(), HostError> {
        self.with_window(key, |host, window| {
            if window.close_requested {
                return Ok(());
            }
            host.render_fresh(window)
        })
    }

    /// 用该窗口最新的呈现快照重绘；隐藏或已关闭的窗口什么也不做。
    pub(super) fn render_fresh(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let update = match self.runtime.presentation_update_of(window.ctx) {
            Ok(update) => update,
            Err(WindowError::Hidden) => return Ok(()),
            Err(error) => return Err(HostError::Snapshot(error)),
        };
        let delta = update.delta().cloned();
        self.render_window(window, update.into_snapshot(), delta)
    }

    /// 重绘当前窗口：运行时呈现未变时复用缓存快照，否则重建快照。
    pub(super) fn render_current(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        if window.last_snapshot.is_some() && window.snapshot_revision == revision {
            return self.render_cached(window);
        }
        self.render_fresh(window)
    }

    /// 读取当前呈现快照：版本未变时借用缓存（取出再放回），否则重建一次。
    pub(super) fn with_presentation<T>(
        &mut self,
        window: &mut WindowHost,
        read: impl FnOnce(&PresentationSnapshot) -> T,
    ) -> Result<T, HostError> {
        let revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        if window.last_snapshot.is_some() && window.snapshot_revision == revision {
            let Some(snapshot) = window.last_snapshot.take() else {
                unreachable!("the cache check guarantees a snapshot");
            };
            let value = read(&snapshot);
            window.last_snapshot = Some(snapshot);
            return Ok(value);
        }
        let snapshot = self
            .runtime
            .presentation_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        Ok(read(&snapshot))
    }

    /// 输入前确保内存场景使用当前快照、环境与滚动偏移。
    ///
    /// `render_window` 在 surface `Timeout`/`Occluded` 时不会更新 `window.scene`；
    /// 指针与键盘输入必须命中最新偏移的场景，因此这里只重建，不呈现。
    ///
    /// 这是纯构建：不运行行 factory，也不调用 `set_row_windows`。第一遍
    /// 场景连同行窗口目标一起返回，由 [`Host::refresh_input_scene`] 在场景
    /// 构建的调用栈之外完成结构 turn（ADR：结构变化不能藏在构建里）。
    pub(super) fn ensure_scene(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<Option<PendingScene>, HostError> {
        // 运行时版本已经前进时缓存快照不再可信；行窗口更新、输入 turn 与
        // 环境代际也会改变版本。
        let revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        // 输入前用最近一次构建的场景重命中指针；悬停变了说明这份场景已经
        // 不能表达当前瞬态，必须重建。
        let hover_changed = self.rehit_hover(window);
        let fresh = !hover_changed
            && window.scene.as_ref().is_some_and(|scene| {
                let key = scene.cache_key();
                scene.scroll_offset() == window.scroll_offset
                    && key.snapshot_revision() == revision
                    && key.env_generation() == window.env_generation
                    && key.icons_version() == self.icons.version()
                    && key.images_version() == self.images.version()
                    && !window.reveal_requested
                    && window.reveal_node.is_none()
            });
        if fresh {
            return Ok(None);
        }
        // 偏好驱动的重绘保持已挂载行窗口（ADR-0022）：输入路径与绘制路径
        // 使用同一判据。只有需要换快照时才记下上一份快照的行带元数据：
        // 焦点、文本编辑与外观变化不改变它；行带身份、挂载起点、行高声明
        // 或总行数变化才重算窗口。
        let stale = window.snapshot_revision != revision || window.last_snapshot.is_none();
        let deferred_bands = if stale && window.defer_row_window_sync {
            window
                .last_snapshot
                .as_ref()
                .map(|snapshot| snapshot.row_bands().to_vec())
        } else {
            None
        };
        let mut delta = None;
        if stale {
            match self.runtime.presentation_update_of(window.ctx) {
                Ok(update) => {
                    delta = update.delta().cloned();
                    window.last_snapshot = Some(update.into_snapshot());
                    window.snapshot_revision = revision;
                }
                Err(WindowError::Hidden) => return Ok(None),
                Err(error) => return Err(HostError::Snapshot(error)),
            }
        }
        // 快照先取出再放回：输入前同步场景不复制 snapshot。
        let Some(snapshot) = window.last_snapshot.take() else {
            return Ok(None);
        };
        let result = (|| {
            let (width, height) = client_size(window.hwnd())?;
            if width == 0 || height == 0 {
                window.accessibility.clear();
                *window.a11y_published_meta.borrow_mut() = None;
                window.a11y_suppressed = true;
                return Ok(None);
            }
            let scene = self.build_scene_with_reveal(
                window,
                &snapshot,
                delta.as_ref(),
                width,
                height,
                false,
            )?;
            // 快照没变时行带必然相同；显露可能已经改变滚动偏移并清除
            // defer，此时按新几何同步窗口。
            let deferred = window.defer_row_window_sync
                && (!stale || deferred_bands.as_deref() == Some(snapshot.row_bands()));
            let row_windows = if deferred {
                PendingRowWindows::default()
            } else {
                window.defer_row_window_sync = false;
                pending_row_windows(&scene)
            };
            Ok(Some(PendingScene { scene, row_windows }))
        })();
        window.last_snapshot = Some(snapshot);
        window.snapshot_revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
        result
    }

    /// 把一个窗口的新快照渲染到它自己的 surface；共享 renderer 按目标尺寸切换。
    pub(super) fn render_window(
        &mut self,
        window: &mut WindowHost,
        mut snapshot: PresentationSnapshot,
        delta: Option<PresentationDelta>,
    ) -> Result<(), HostError> {
        let snapshot_changed = window.last_snapshot.as_ref() != Some(&snapshot);
        if self.render_snapshot(window, &mut snapshot, delta.as_ref(), snapshot_changed)? {
            self.adopt_rendered_snapshot(window, snapshot);
        }
        Ok(())
    }

    /// 用缓存的快照重绘；滚动、悬停与 pressed 都是宿主瞬态，不需要重建运行时快照。
    ///
    /// 快照先取出再放回，整个路径不复制 snapshot。窗口化 `For` 在此发现需要
    /// 更换挂载窗口时，会用运行时的新快照替换缓存并更新版本。
    pub(super) fn render_cached(&mut self, window: &mut WindowHost) -> Result<(), HostError> {
        let Some(mut snapshot) = window.last_snapshot.take() else {
            return Ok(());
        };
        let result = self.render_snapshot(window, &mut snapshot, None, false);
        match result {
            Ok(true) => self.adopt_rendered_snapshot(window, snapshot),
            Ok(false) => window.last_snapshot = Some(snapshot),
            Err(error) => {
                window.last_snapshot = Some(snapshot);
                return Err(error);
            }
        }
        Ok(())
    }

    /// 渲染成功后采用本次使用的快照。
    ///
    /// 事实处理器在这次渲染的 `commit_scene` 中提交了新状态时，刚画出的快照
    /// 已经过期：不能把它标记成当前版本，否则下一次重绘会从缓存重放旧场景。
    /// 清掉快照基线，下一次重绘按运行时的新 revision 重建。
    pub(super) fn adopt_rendered_snapshot(
        &mut self,
        window: &mut WindowHost,
        snapshot: PresentationSnapshot,
    ) {
        if window.paint_requested {
            window.last_snapshot = None;
            return;
        }
        window.last_snapshot = Some(snapshot);
        window.snapshot_revision = self
            .runtime
            .presentation_revision_of(window.ctx)
            .unwrap_or(window.snapshot_revision);
    }

    /// 构建场景并呈现；返回本次是否成功呈现。
    ///
    /// 只有成功呈现才提交场景并返回 `Ok(true)`；`Timeout` / `Occluded` /
    /// `Lost` 与零尺寸保留 `paint_requested` 并返回 `Ok(false)`，下一次
    /// 绘制重试同一份 damage，屏幕上继续显示上一帧。
    ///
    /// 窗口化 `For` 的第一遍场景提供行带几何；需要更换挂载窗口时，宿主先按
    /// 焦点策略结束焦点，再应用窗口并用新快照重建一次。一帧最多两遍场景。
    pub(super) fn render_snapshot(
        &mut self,
        window: &mut WindowHost,
        snapshot: &mut PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        snapshot_changed: bool,
    ) -> Result<bool, HostError> {
        self.reject_latched_loss()?;
        // 丢失回调先置位信号、再投递消息；消息处理前阶段仍是 `Clear`，
        // `AwaitingPresent` 也可能因重建设备再次丢失而落后于丢失序号。
        // 两种情况下这一帧都不能创建 surface，也不能呈现。
        let stale_proving =
            self.loss_phase == LossPhase::AwaitingPresent && self.loss.epoch() != self.loss_epoch;
        if (self.loss_phase == LossPhase::Clear && self.loss.is_lost()) || stale_proving {
            self.loss_phase = LossPhase::Pending;
            return Ok(false);
        }
        if self.loss_phase == LossPhase::Pending && !self.recovering {
            // 上一次尝试已失败并排入重试，surface 为空；这一帧留给重试之后。
            window.paint_requested = true;
            return Ok(false);
        }
        window.staged_resize_frame = None;
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            // 零尺寸（如最小化）没有可呈现的帧；撤销动画/光标定时器、卸除离载视觉并清空同步时钟，
            // 避免最小化期间空转或恢复后因陈旧时钟产生大幅跳帧。
            window.offload.clear(window.dcomp.as_ref());
            if let Some(timer) = window.blink_timer.take() {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
            if let Some(timer) = window.motion_timer.take() {
                // 安全：定时器属于本窗口；重复销毁安全。
                unsafe {
                    let _ = KillTimer(Some(window.hwnd()), timer);
                }
            }
            window.vblank_active = false;
            self.sync_vblank_state();
            window.motion_clock = None;
            window.last_presented_geom = None;
            window.paint_requested = true;
            window.accessibility.clear();
            *window.a11y_published_meta.borrow_mut() = None;
            window.a11y_suppressed = true;
            return Ok(false);
        }
        if !self.ensure_surface_for_size(window, width, height)? {
            return Ok(false);
        }
        // 安全：`hwnd` 由窗口条目持有。
        let dpi = unsafe { GetDpiForWindow(window.hwnd()) };
        // 同步 Win32 DWM 标题栏深浅色，避免深色主题窗口保留亮色标题栏。
        let dark_bar = snapshot.appearance() == Appearance::Dark;
        if window.last_dark_title_bar != Some(dark_bar) {
            crate::host::preferences::apply_window_dark_title_bar(window.hwnd(), dark_bar);
            window.last_dark_title_bar = Some(dark_bar);
        }
        let scene =
            self.build_scene_with_reveal(window, snapshot, delta, width, height, snapshot_changed)?;
        if !self.presented_since_rebuild {
            crate::host::window::trace_startup("render:build_scene_done");
        }
        // 行带几何来自第一遍；行窗口结构 turn 在场景构建之外应用，只有真的
        // 变化时才用运行时的新快照建第二遍。行带顶端锚定在内容起点，两遍
        // 场景的偏移一致且精确。
        //
        // 环境偏好只改变行高与几何：只要行带元数据没有变化就保持已挂载
        // 窗口，避免卸载窗口外行并推进树 revision。焦点、编辑值与外观变化
        // 只改变快照内容，不进入行带元数据；行带身份、挂载起点、行高声明
        // 或总行数变化才是需要重算窗口的结构变化（ADR-0022）。
        let row_bands_changed = snapshot_changed
            && window
                .last_snapshot
                .as_ref()
                .is_none_or(|previous| previous.row_bands() != snapshot.row_bands());
        let row_windows = if window.defer_row_window_sync && !row_bands_changed {
            PendingRowWindows::default()
        } else {
            window.defer_row_window_sync = false;
            pending_row_windows(&scene)
        };
        let scene = self.apply_row_windows(
            window,
            snapshot,
            PendingScene { scene, row_windows },
            (width, height),
        )?;
        if let Err(GpuError::DeviceLost { .. }) =
            sync_backdrop_surface(&self.device, window, scene.palette().background)
        {
            window.persistent_target.invalidate();
            window.last_presented_geom = None;
            window.paint_requested = true;
            self.surface_lost()?;
            return Ok(false);
        }
        let allow_offload = self.show_windows
            && !self.adapter_is_warp
            && !window.in_size_move
            && window.enabled
            && !window.close_requested
            && self.runtime.window_accepts_input(window.ctx);
        let offload_stage =
            window
                .offload
                .sync_stage(&self.device, window.dcomp.as_ref(), &scene, allow_offload);
        if !self.presented_since_rebuild {
            crate::host::window::trace_startup("render:offload_sync_done");
        }
        // 调色板由场景按 `SceneEnv` 主题派生；它也是绘制记录的失效输入。
        // 先按已应用记录与主交换链省略项产出 damage，再决定是否呈现：零 damage 的帧不重建
        // 记录，也不请求重绘。被跳过的帧不推进基线，下一次绘制重试同一份。
        let stats = window
            .paint
            .prepare_with_omissions(&scene, &offload_stage.omitted_items);
        let swap_exact =
            window.surface_config.width == width && window.surface_config.height == height;
        let use_persistent = (swap_exact && !window.in_size_move)
            || !window.surface_config.can_direct_copy_present();
        let surface_has_uncommitted_dirty = window
            .surface
            .as_ref()
            .is_some_and(|s| !s.damage_tracker().uncommitted_dirty().is_empty());
        if stats.damage().is_empty()
            && !window.paint_region
            && !window.surface_needs_present
            && !surface_has_uncommitted_dirty
            && !offload_stage.needs_fence_sync
            && (!use_persistent
                || (window.persistent_target.is_valid()
                    && !window.persistent_target.has_uncommitted_dirty()))
            && self.idle_frame_presentable()
        {
            if let Some(dcomp) = window.dcomp.as_mut() {
                dcomp.update_clip_and_commit_with_force(
                    width,
                    height,
                    offload_stage.dcomp_dirty,
                )?;
                window.offload.mark_committed();
            }
            window.last_presented_geom = Some((
                width,
                height,
                dpi,
                snapshot.revision(),
                window.env_generation,
                window.interaction.generation(),
            ));
            // 画面与已应用帧一致；场景仍然提交给输入、无障碍与命中使用。
            let facts_changed = commit_scene(self, window, snapshot, scene);
            window.paint.commit();
            window.preserve_press_on_next_rebuild = false;
            window.paint_requested = false;
            // SAFETY: 画面已与最新场景一致，清除系统更新区域避免重复 `WM_PAINT`。
            unsafe {
                let _ = ValidateRect(Some(window.hwnd()), None);
            }
            if facts_changed {
                // 事实处理器提交了新状态；只请求下一条宿主回合重绘，不在
                // 渲染路径里递归重建场景。
                window.paint_requested = true;
                request_repaint(window);
            }
            // 场景可能携带不改变像素的更新（例如焦点几何边界）；候选窗口
            // 位置仍按最新场景结算。
            self.position_ime(window, snapshot);
            if self.sync_caret_blink_timer(window, snapshot) {
                window.paint_requested = true;
                request_repaint(window);
            }
            schedule_motion_frame(self, window);
            return Ok(true);
        }
        let working_fmt = window.surface_config.working_target_format();
        let target = target_config(working_fmt, width, height)?;
        if self.renderer_target != target {
            self.renderer.resize(target);
            self.renderer_target = target;
        }
        let mut reconfigured = false;
        loop {
            let frame = match self.next_surface_status(window)? {
                AcquireOutcome::Ok(frame) | AcquireOutcome::Suboptimal(frame) => frame,
                AcquireOutcome::Timeout | AcquireOutcome::Occluded => {
                    // 没有拿到可呈现的帧：仅在此类跳过呈现路径标记系统更新区域与未提交脏区，
                    // 正常成功呈现路径跳过冗余 `InvalidateRect` 内核往返。
                    self.mark_damage_region(window, &scene, &stats);
                    window
                        .persistent_target
                        .note_uncommitted(stats.damage(), scene.viewport());
                    window.paint_requested = true;
                    schedule_motion_frame_for(
                        self,
                        window,
                        scene.cpu_frame_delay(window.offload.realized_ids()),
                        scene.is_animating(),
                    );
                    return Ok(false);
                }
                AcquireOutcome::Outdated => {
                    window.persistent_target.invalidate();
                    window.surface_needs_present = true;
                    window.last_presented_geom = None;
                    if reconfigured {
                        return Err(HostError::Surface(String::from(
                            "the surface stayed outdated after reconfiguration",
                        )));
                    }
                    let cfg = window.surface_config;
                    let device = self.device.clone();
                    match self.current_surface_mut(window)?.configure(&device, cfg) {
                        Ok(()) => {}
                        Err(GpuError::DeviceLost { .. }) => {
                            window.paint_requested = true;
                            self.surface_lost()?;
                            return Ok(false);
                        }
                        Err(error) => return Err(HostError::Surface(error.to_string())),
                    }
                    if !offload_stage.dcomp_dirty
                        && let Some(dcomp) = window.dcomp.as_ref()
                    {
                        dcomp.commit()?;
                    }
                    reconfigured = true;
                    continue;
                }
                AcquireOutcome::DeviceLost => {
                    window.persistent_target.invalidate();
                    window.last_presented_geom = None;
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(false);
                }
                AcquireOutcome::Validation => {
                    window.persistent_target.invalidate();
                    window.last_presented_geom = None;
                    window.paint_requested = true;
                    self.validation_status()?;
                    return Ok(false);
                }
            };
            let (frame_tex, frame_view) = self.current_surface(window)?.frame_handles(&frame);
            if self.adapter_is_warp && self.last_warp_frame_fence > 0 {
                // 在 WARP 软件适配器下将命令队列在途深度限制在 ≤ 1 帧，避免连续高速重绘
                // 在单线程软件光栅化队列中堆积并在关闭/重建时引发排空超时。
                let _ = self.device.wait_fence(self.last_warp_frame_fence, 2_000);
            }
            let mut rec = self.device.create_command_recorder(Some("zenui frame"));
            let swap_exact =
                window.surface_config.width == width && window.surface_config.height == height;
            let use_output_pass = !window.surface_config.can_direct_copy_present();
            let use_persistent = (swap_exact && !window.in_size_move) || use_output_pass;
            // 可见硬件稳态使用 `sync_interval = 1` 启用 `FLIP_SEQUENTIAL` 精确 `R_cur` 局部呈现；
            // 隐藏窗口、WARP 软件适配器与拖拽缩放走 `sync_interval = 0` 非阻塞全帧呈现。
            let sync_interval =
                if window.native.shown && !window.in_size_move && !self.adapter_is_warp {
                    1
                } else {
                    0
                };
            let must_present_full = window.surface_needs_present
                || self.loss_phase != LossPhase::Clear
                || offload_stage.dcomp_dirty
                || offload_stage.needs_fence_sync;

            enum PresentAction {
                SkipEmpty(Vec<RectU32>),
                Persistent {
                    effective_damage: Vec<RectU32>,
                    dirty_rects: Vec<RectU32>,
                    sync_interval: u32,
                },
                DirectFull,
            }

            let (submitted_full_frame, present_action) = if use_persistent {
                let render_stats = match self
                    .renderer
                    .render_prepared_persistent_with_omissions_recorder(
                        &scene,
                        &mut window.paint,
                        &offload_stage.omitted_items,
                        &mut window.persistent_target,
                        &mut rec,
                    ) {
                    Ok(s) => s,
                    Err(error) => {
                        self.renderer.rollback_unsubmitted_frame();
                        window.persistent_target.invalidate();
                        if reconfigured {
                            return Err(HostError::Render(error));
                        }
                        self.surface_lost()?;
                        return Ok(false);
                    }
                };
                let effective_damage = window
                    .persistent_target
                    .last_encoded_physical_rects()
                    .to_vec();
                let plan = if must_present_full {
                    PresentPlan::FullFrame
                } else {
                    self.current_surface(window)?.plan_frame_present(
                        &frame,
                        &effective_damage,
                        sync_interval,
                    )
                };
                let action = match plan {
                    PresentPlan::SkipEmpty => PresentAction::SkipEmpty(effective_damage),
                    PresentPlan::Partial { dirty_rects } => {
                        transfer_persistent_to_swapchain(
                            &mut self.renderer,
                            &mut rec,
                            window.persistent_target.texture_id(),
                            window.persistent_target.view_id(),
                            frame_tex,
                            frame_view,
                            &window.surface_config,
                            width,
                            height,
                            Some(&dirty_rects),
                        );
                        PresentAction::Persistent {
                            effective_damage,
                            dirty_rects,
                            sync_interval,
                        }
                    }
                    PresentPlan::FullFrame => {
                        transfer_persistent_to_swapchain(
                            &mut self.renderer,
                            &mut rec,
                            window.persistent_target.texture_id(),
                            window.persistent_target.view_id(),
                            frame_tex,
                            frame_view,
                            &window.surface_config,
                            width,
                            height,
                            None,
                        );
                        PresentAction::Persistent {
                            effective_damage,
                            dirty_rects: Vec::new(),
                            sync_interval,
                        }
                    }
                };
                (Some(!render_stats.partial_encode()), action)
            } else {
                window.persistent_target.invalidate();
                if let Err(error) = self.renderer.render_prepared_with_omissions_recorder(
                    &scene,
                    &mut window.paint,
                    &offload_stage.omitted_items,
                    frame_view,
                    &mut rec,
                ) {
                    self.renderer.rollback_unsubmitted_frame();
                    if reconfigured {
                        return Err(HostError::Render(error));
                    }
                    self.surface_lost()?;
                    return Ok(false);
                }
                (None, PresentAction::DirectFull)
            };
            let submit_result = self.device.submit(self.device.finish_recorder(rec));
            if submit_result.is_ok() {
                self.renderer.clear_post_ephemeral_bgs();
            } else {
                self.renderer.rollback_unsubmitted_frame();
            }
            if let Err(error) = submit_result {
                if matches!(error, GpuError::DeviceLost { .. }) {
                    window.persistent_target.invalidate();
                    window.last_presented_geom = None;
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(false);
                }
                if reconfigured {
                    window.persistent_target.invalidate();
                    return Err(HostError::Render(zenui_render::RenderError::Render {
                        message: error.to_string(),
                    }));
                }
                self.surface_lost()?;
                return Ok(false);
            }
            if self.adapter_is_warp {
                self.last_warp_frame_fence = self.device.last_submitted_fence();
            }
            if !self.presented_since_rebuild {
                crate::host::window::trace_startup("render:encode_submit_done");
            }
            if let Some(was_full) = submitted_full_frame {
                window
                    .persistent_target
                    .commit_submitted(scene.build_id(), was_full);
            }
            if offload_stage.needs_fence_sync && !self.adapter_is_warp {
                let _ = self.device.signal_and_wait_fence(4);
            }

            #[derive(Clone, Copy, PartialEq, Eq)]
            enum FramePresentOutcome {
                Presented,
                SkippedEmpty,
                Deferred,
            }

            let present_result: Result<FramePresentOutcome, GpuError> = match present_action {
                PresentAction::SkipEmpty(effective_damage) => {
                    drop(frame);
                    self.current_surface_mut(window)?
                        .note_present_deferred(&effective_damage);
                    Ok(FramePresentOutcome::SkippedEmpty)
                }
                PresentAction::Persistent {
                    effective_damage,
                    dirty_rects,
                    sync_interval,
                } => {
                    #[cfg(test)]
                    let forced = self.forced_present_outcomes.pop_front();
                    #[cfg(not(test))]
                    let forced: Option<PresentOutcome> = None;
                    if matches!(forced, Some(PresentOutcome::Deferred)) {
                        drop(frame);
                        let fallback_full = [RectU32::new(0, 0, width, height)];
                        let deferred_damage = if effective_damage.is_empty() {
                            &fallback_full[..]
                        } else {
                            &effective_damage[..]
                        };
                        self.current_surface_mut(window)?
                            .note_present_deferred(deferred_damage);
                        Ok(FramePresentOutcome::Deferred)
                    } else {
                        self.current_surface_mut(window)?
                            .present_with_damage(
                                frame,
                                &effective_damage,
                                &dirty_rects,
                                sync_interval,
                            )
                            .map(|o| match o {
                                PresentOutcome::Presented => FramePresentOutcome::Presented,
                                PresentOutcome::Deferred => FramePresentOutcome::Deferred,
                            })
                    }
                }
                PresentAction::DirectFull => {
                    #[cfg(test)]
                    let forced = self.forced_present_outcomes.pop_front();
                    #[cfg(not(test))]
                    let forced: Option<PresentOutcome> = None;
                    if matches!(forced, Some(PresentOutcome::Deferred)) {
                        drop(frame);
                        let full = [RectU32::new(0, 0, width, height)];
                        self.current_surface_mut(window)?
                            .note_present_deferred(&full);
                        Ok(FramePresentOutcome::Deferred)
                    } else {
                        self.current_surface_mut(window)?
                            .present_full(frame, 0)
                            .map(|o| match o {
                                PresentOutcome::Presented => FramePresentOutcome::Presented,
                                PresentOutcome::Deferred => FramePresentOutcome::Deferred,
                            })
                    }
                }
            };
            let present_outcome = match present_result {
                Ok(FramePresentOutcome::Deferred) => {
                    self.mark_damage_region(window, &scene, &stats);
                    window
                        .persistent_target
                        .note_uncommitted(stats.damage(), scene.viewport());
                    window.paint_requested = true;
                    schedule_motion_frame_for(
                        self,
                        window,
                        scene.cpu_frame_delay(window.offload.realized_ids()),
                        scene.is_animating(),
                    );
                    return Ok(false);
                }
                Ok(outcome) => outcome,
                Err(GpuError::DeviceLost { .. }) => {
                    window.persistent_target.invalidate();
                    window.last_presented_geom = None;
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(false);
                }
                Err(error) => {
                    window.persistent_target.invalidate();
                    return Err(HostError::Surface(error.to_string()));
                }
            };
            if let Some(dcomp) = window.dcomp.as_mut() {
                dcomp.update_clip_and_commit_with_force(
                    width,
                    height,
                    offload_stage.dcomp_dirty,
                )?;
                window.offload.mark_committed();
            }
            window.surface_needs_present = false;
            window.last_presented_geom = Some((
                width,
                height,
                dpi,
                snapshot.revision(),
                window.env_generation,
                window.interaction.generation(),
            ));
            if present_outcome == FramePresentOutcome::Presented {
                #[cfg(test)]
                {
                    self.counters.presents += 1;
                }
                self.presented_since_rebuild = true;
                if self.loss_phase == LossPhase::AwaitingPresent
                    && self.loss.clear_if(self.loss_epoch)
                {
                    self.loss_phase = LossPhase::Clear;
                    self.loss_epoch = 0;
                    // 第一次成功呈现补上了缺失的证明性呈现，本轮尝试到此结束。
                    self.recovery_attempts = 0;
                    self.attempt_adapter = None;
                }
            }
            let facts_changed = commit_scene(self, window, snapshot, scene);
            // 成功呈现把待编码记录换成已应用基线；系统更新区域由这一帧覆盖
            // 整个客户区，清除后不再产生一次冗余重绘。
            window.paint.commit();
            window.paint_region = false;
            // 安全：只清除本窗口的更新区域；HWND 由窗口条目持有。
            unsafe {
                let _ = ValidateRect(Some(window.hwnd()), None);
            }
            // 本帧的全部场景构建（首遍与行窗口第二遍）都已完成；按压保留
            // 只覆盖这一次滚动帧，不延续到之后的无关重建。
            window.preserve_press_on_next_rebuild = false;
            window.paint_requested = facts_changed;
            if facts_changed {
                request_repaint(window);
            }
            self.position_ime(window, snapshot);
            if self.sync_caret_blink_timer(window, snapshot) {
                window.paint_requested = true;
                request_repaint(window);
            }
            schedule_motion_frame(self, window);
            return Ok(true);
        }
    }

    /// 设备与丢失状态允许直接跳过呈现：没有待证明的恢复，画面也没有 damage。
    ///
    /// 恢复期间必须真正呈现一帧来证明新设备；零 damage 跳过会让恢复永远
    /// 等不到证明性呈现。
    fn idle_frame_presentable(&self) -> bool {
        self.loss_phase == LossPhase::Clear && !self.recovering
    }

    /// 用 damage 标记系统更新区域（`InvalidateRect`），不参与像素合成。
    ///
    /// 已经标记过的窗口不重复标记：被 `Timeout` / `Occluded` 跳过的帧保留
    /// 区域与 `paint_requested`，重试路径不再触发新消息，避免忙循环。
    fn mark_damage_region(&mut self, window: &mut WindowHost, scene: &Scene, stats: &PaintStats) {
        if window.paint_region {
            return;
        }
        let Some(bounds) = stats.damage().bounds() else {
            return;
        };
        let scale = scene.viewport().scale();
        let rect = RECT {
            left: (bounds.x * scale).floor() as i32,
            top: (bounds.y * scale).floor() as i32,
            right: (bounds.right() * scale).ceil() as i32,
            bottom: (bounds.bottom() * scale).ceil() as i32,
        };
        // 安全：只标记本窗口的更新区域；失败时保留 paint_requested，绘制
        // 路径仍会同步重试。
        unsafe {
            let _ = InvalidateRect(Some(window.hwnd()), Some(&rect), false);
        }
        window.paint_region = true;
        #[cfg(test)]
        {
            window.last_paint_region = Some(rect);
        }
    }

    /// 取下一帧的 surface 状态；测试可注入一次状态而不经过真实交换链。
    pub(super) fn next_surface_status(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<AcquireOutcome<Dx12SurfaceFrame>, HostError> {
        #[cfg(test)]
        if let Some(status) = self.forced_surface_statuses.pop_front() {
            return Ok(match status {
                zenui_gpu::AcquireStatus::Timeout => AcquireOutcome::Timeout,
                zenui_gpu::AcquireStatus::Occluded => AcquireOutcome::Occluded,
                zenui_gpu::AcquireStatus::Outdated => AcquireOutcome::Outdated,
                zenui_gpu::AcquireStatus::DeviceLost => AcquireOutcome::DeviceLost,
                zenui_gpu::AcquireStatus::Validation => AcquireOutcome::Validation,
                zenui_gpu::AcquireStatus::Ok | zenui_gpu::AcquireStatus::Suboptimal => {
                    return Ok(self.current_surface_mut(window)?.acquire_next_frame());
                }
            });
        }
        Ok(self.current_surface_mut(window)?.acquire_next_frame())
    }

    /// 信号已置位时，`Validation` 是设备移除的级联错误；否则是 API misuse。
    pub(super) fn validation_status(&mut self) -> Result<(), HostError> {
        if self.loss.is_lost() {
            self.surface_lost()?;
            return Ok(());
        }
        Err(HostError::Surface(String::from(
            "the surface failed validation; rebuilding would mask an API misuse",
        )))
    }

    /// 标记设备丢失；消息处理结束后由 [`Host::recover_device`] 统一重建。
    pub(super) fn surface_lost(&mut self) -> Result<(), HostError> {
        if self.recovering {
            return Err(HostError::Surface(String::from(
                "the surface stayed lost after rebuilding",
            )));
        }
        self.loss.mark_lost();
        self.loss_phase = LossPhase::Pending;
        Ok(())
    }

    /// 在尝试上限内重建 device/queue/renderer 与全部 surface，然后重绘。
    ///
    /// 丢失信号跨重建保留；只有新设备成功呈现至少一帧且恢复期间没有新的
    /// 丢失/渲染失败时才清除。没有可见窗口时停在 `AwaitingPresent`，不会
    /// 因为重复消息反复创建设备。失败的尝试排入一条恢复消息并回到消息循环；
    /// 达到上限后锁存一个 [`HostError::DeviceLost`]，之后的调用不再创建设备。
    pub(super) fn recover_device(&mut self) -> Result<(), HostError> {
        if self.recovering {
            return Ok(());
        }
        if let Some(error) = &self.latched_loss {
            return Err(HostError::DeviceLost(Box::new(error.clone())));
        }
        if self.loss_phase != LossPhase::Pending {
            return Ok(());
        }
        if self.recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
            // 重建成功的设备在证明性呈现之前又丢了：本轮尝试已经用尽。
            return Err(self.latch_device_lost(String::from(
                "the device was lost again before a proving present",
            )));
        }
        self.recovery_attempts += 1;
        self.attempt_adapter = None;
        let epoch = self.loss.epoch();
        self.recovering = true;
        self.presented_since_rebuild = false;
        let result = self.rebuild_presentations().and_then(|()| self.render());
        self.recovering = false;
        match result {
            Ok(()) => {
                if self.loss.epoch() != epoch {
                    self.loss_phase = LossPhase::Pending;
                } else if self.presented_since_rebuild {
                    if self.loss.clear_if(epoch) {
                        self.loss_phase = LossPhase::Clear;
                        self.loss_epoch = 0;
                        self.recovery_attempts = 0;
                        self.attempt_adapter = None;
                    } else {
                        self.loss_phase = LossPhase::AwaitingPresent;
                        self.loss_epoch = epoch;
                    }
                } else {
                    self.loss_phase = LossPhase::AwaitingPresent;
                    self.loss_epoch = epoch;
                }
                Ok(())
            }
            Err(error) => {
                let message = error.to_string();
                if self.recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
                    Err(self.latch_device_lost(message))
                } else {
                    // 信号保持置位；下一条消息在上限内重试，不阻塞 UI 线程。
                    self.loss.post_from_host(self.device_generation);
                    Err(error)
                }
            }
        }
    }

    /// 本轮丢失事件达到上限后的终止错误；之后的调用直接返回它。
    pub(super) fn reject_latched_loss(&self) -> Result<(), HostError> {
        match &self.latched_loss {
            Some(error) => Err(HostError::DeviceLost(Box::new(error.clone()))),
            None => Ok(()),
        }
    }

    /// 锁存终止错误；之后不再创建设备，也不清除丢失信号。
    pub(super) fn latch_device_lost(&mut self, message: String) -> HostError {
        let error = DeviceLostError {
            attempts: self.recovery_attempts,
            adapter: self
                .attempt_adapter
                .clone()
                .unwrap_or_else(|| self.adapter_info()),
            message,
        };
        self.latched_loss = Some(error.clone());
        HostError::DeviceLost(Box::new(error))
    }

    /// 当前 device 代是否可以创建 surface。
    ///
    /// 丢失回调先置位信号、再投递消息；消息处理前阶段仍是 `Clear`，但那时
    /// 的 device 已经失效。`AwaitingPresent` 只欠一次呈现，新窗口可以在已
    /// 重建的 device 上建 surface；丢失序号前进后（重建后的设备又丢了）
    /// 才再次禁止。
    pub(super) fn can_create_surface(&self) -> bool {
        if self.latched_loss.is_some() {
            return false;
        }
        match self.loss_phase {
            LossPhase::Clear => !self.loss.is_lost(),
            LossPhase::Pending => false,
            LossPhase::AwaitingPresent => self.loss.epoch() == self.loss_epoch,
        }
    }

    /// 用指定窗口自己的场景渲染到离屏纹理并读回 BGRA 像素；隐藏 CI smoke 使用。
    ///
    /// 设备丢失期间返回 [`HostError::Surface`]；读回不会在旧设备上继续。
    pub fn read_frame(&mut self, key: &str) -> Result<Frame, HostError> {
        self.reject_latched_loss()?;
        let stale_proving =
            self.loss_phase == LossPhase::AwaitingPresent && self.loss.epoch() != self.loss_epoch;
        if self.loss_phase == LossPhase::Pending
            || (self.loss_phase == LossPhase::Clear && self.loss.is_lost())
            || stale_proving
        {
            return Err(HostError::Surface(String::from(
                "the device is lost; readback needs the rebuilt device",
            )));
        }
        let hwnd = self
            .hwnd(key)
            .ok_or_else(|| HostError::UnknownWindow(key.to_owned()))?;
        let key = self
            .key_for(hwnd)
            .expect("the HWND belongs to a live window");
        self.with_window(key, |host, window| host.read_frame_inner(window))
    }

    pub(super) fn read_frame_inner(&mut self, window: &mut WindowHost) -> Result<Frame, HostError> {
        let update = self
            .runtime
            .presentation_update_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let delta = update.delta().cloned();
        let snapshot = update.into_snapshot();
        if !self.ensure_surface(window)? {
            return Err(HostError::Surface(String::from(
                "the device is lost; readback needs the rebuilt device",
            )));
        }
        let (width, height) = client_size(window.hwnd())?;
        if width == 0 || height == 0 {
            return Err(HostError::Readback(String::from(
                "cannot read a frame from an empty client area",
            )));
        }
        let snapshot_changed = window.last_snapshot.as_ref() != Some(&snapshot);
        let scene = self.build_scene(
            window,
            &snapshot,
            delta.as_ref(),
            width,
            height,
            snapshot_changed,
        )?;
        let format = TextureFormat::Bgra8Unorm;
        let target = target_config(format, width, height)?;
        if self.renderer_target != target {
            self.renderer.resize(target);
            self.renderer_target = target;
        }
        let texture = self
            .device
            .create_texture(&TextureDescriptor::d2(
                Some("zenui host readback"),
                width,
                height,
                format,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            ))
            .map_err(|error| HostError::Readback(error.to_string()))?;
        let view = match self
            .device
            .create_texture_view(texture, &TextureViewDescriptor::default())
        {
            Ok(v) => v,
            Err(error) => {
                self.device.destroy_texture(texture);
                return Err(HostError::Readback(error.to_string()));
            }
        };
        // 离屏读回显式不传递 DComp 离载省略列表（对齐 `NativeVisualPlan::omitted_items_for_mode(true) == &[]`），
        // 保证离屏读回 100% 呈现完整 `Scene::display_list` 内容。
        let render_res = self.renderer.render_to_view(&scene, view);
        let rb_res = render_res.and_then(|()| {
            self.device
                .readback_texture(texture, Extent3d::d2(width, height), format)
                .map_err(|error| zenui_render::RenderError::Render {
                    message: error.to_string(),
                })
        });
        self.device.destroy_texture_view(view);
        self.device.destroy_texture(texture);
        let rb = rb_res.map_err(HostError::Render)?;
        let width_px = width as usize;
        let row = rb.bytes_per_row as usize;
        let mut pixels = Vec::with_capacity(width_px * height as usize * 4);
        for y in 0..height as usize {
            let start = y * row;
            let end = start + width_px * 4;
            pixels.extend_from_slice(&rb.bytes[start..end]);
        }
        // 读回会提交快照、版本与缓存。若文本缩放等偏好留下的 defer 仍然
        // 生效，这次提交不能顺带吞掉行带结构变化：先与读回前的快照比较
        // 行带（身份、顶端 spacer、行高声明、挂载起点与总行数）。行带变化
        // 或还没有基线时结束 defer，下一次绘制或输入按新几何重算窗口；
        // 读回本身不挂载行。
        let row_bands_changed = window.defer_row_window_sync
            && window
                .last_snapshot
                .as_ref()
                .is_none_or(|previous| previous.row_bands() != snapshot.row_bands());
        // 离屏读回不是呈现：不清除 damage，屏幕上仍是上一帧。场景与缓存
        // 同步供输入与后续绘制使用，避免下一次呈现把同一快照当成新快照
        // 并再次清空滚轮 residue。
        if commit_scene(self, window, &snapshot, scene) {
            // 读回的是事实生效前构建的场景；处理器提交的新状态要用下一次
            // 重建的帧交付，不能把这个快照标记成当前版本。
            window.paint_requested = true;
            window.last_snapshot = None;
        } else {
            window.snapshot_revision = self
                .runtime
                .presentation_revision_of(window.ctx)
                .unwrap_or(window.snapshot_revision);
            window.last_snapshot = Some(snapshot);
        }
        if row_bands_changed {
            window.defer_row_window_sync = false;
        }
        Ok(Frame {
            width,
            height,
            pixels,
        })
    }

    pub(super) fn current_surface<'a>(
        &self,
        window: &'a WindowHost,
    ) -> Result<&'a Dx12Surface, HostError> {
        window
            .surface
            .as_ref()
            .ok_or_else(|| HostError::Surface(String::from("the surface is not available")))
    }

    pub(super) fn current_surface_mut<'a>(
        &self,
        window: &'a mut WindowHost,
    ) -> Result<&'a mut Dx12Surface, HostError> {
        window
            .surface
            .as_mut()
            .ok_or_else(|| HostError::Surface(String::from("the surface is not available")))
    }

    /// 为新 device 分配代际并安装丢失回调；每次尝试都消耗一个代际。
    pub(super) fn install_device_callback(&mut self, device: &Dx12Device) -> u64 {
        let generation = self.next_device_generation.wrapping_add(1).max(1);
        self.next_device_generation = generation;
        install_loss_callback(device, &self.loss, generation);
        generation
    }

    /// 测试注入一次重建失败；只存在于测试构建。
    #[cfg(test)]
    pub(super) fn inject_rebuild_failure(&mut self) -> Result<(), HostError> {
        if self.injected_rebuild_failures == 0 {
            return Ok(());
        }
        self.injected_rebuild_failures -= 1;
        Err(HostError::Device(String::from("injected rebuild failure")))
    }

    /// 为新窗口创建并挂接 4×4 底衬与主内容交换链（测试构建可注入 `DeviceLost`）。
    pub(super) fn create_surfaces_for_new_window(
        &mut self,
        hwnd: HWND,
        dcomp: &DCompWindowState,
        width: u32,
        height: u32,
    ) -> Result<(Dx12Surface, SurfaceConfig, Dx12Surface, SurfaceConfig), SurfaceInitError> {
        #[cfg(test)]
        if self.injected_surface_init_losses > 0 {
            self.injected_surface_init_losses -= 1;
            return Err(SurfaceInitError::DeviceLost(String::from(
                "injected add_window surface init device loss",
            )));
        }
        let prefer_flip_sequential = self.show_windows && !self.adapter_is_warp;
        let surface_config = resolve_window_surface_config(
            &self.device,
            hwnd,
            self.color_track,
            width,
            height,
            SurfaceAlphaMode::Opaque,
        );
        create_window_surfaces(&self.device, dcomp, surface_config, prefer_flip_sequential)
    }

    /// 设备丢失后重建原生 `Dx12Device` / `GpuRenderer` 与每个窗口的 `Dx12Surface`。
    ///
    /// 先释放所有旧交换链与旧 `DCompWindowState`；创建新 `Dx12Device` 后为全部存活窗口重建
    /// `DCompWindowState` 与 `Dx12Surface`。失败时保持 surface 为空，由 [`Host::recover_device`]
    /// 在尝试上限内重试；达到上限后锁存终止错误。
    pub(super) fn rebuild_presentations(&mut self) -> Result<(), HostError> {
        if self.windows.is_empty() {
            // 零窗口的常驻宿主没有 surface 可绑定；仍换掉丢失的 device，
            // 保持旧格式与 1×1 目标，窗口重开时再建 surface。
            #[cfg(test)]
            self.inject_rebuild_failure()?;
            let device = request_dx12_device()?;
            self.attempt_adapter = Some(device.adapter_info().clone());
            let generation = self.install_device_callback(&device);
            let format = self.format;
            let target = target_config(format, 1, 1)?;
            let renderer = GpuRenderer::from_backend_device(device.clone(), target);
            self.adapter_is_warp = device.adapter_info().fallback;
            self.last_warp_frame_fence = 0;
            self.renderer = renderer;
            self.renderer_target = target;
            self.device = device;
            self.device_generation = generation;
            return Ok(());
        }
        // 严格排空与析构顺序：先释放所有暂存帧（确保可能触发的 `PRESENT` 转换已入队），
        // 再在旧交换链仍挂接于 DComp 视觉树时排空旧设备 GPU 队列（仅当硬件设备仍存活时执行），
        // 避免无头 WARP 上在途翻转包被孤立；随后清理离载层、解绑 DComp 视觉内容并释放交换链、
        // 持久纹理与旧 `DCompWindowState`（销毁旧 `IDCompositionTarget`）。
        for window in self.windows.values_mut() {
            window.staged_resize_frame = None;
        }
        self.device.drain_gpu_queue(5_000);
        self.last_warp_frame_fence = 0;
        for window in self.windows.values_mut() {
            window.offload.clear(window.dcomp.as_ref());
            if let Some(dcomp) = window.dcomp.as_ref() {
                let _ = dcomp.set_content_swap_chain(None);
                let _ = dcomp.set_backdrop_swap_chain(None);
                let _ = dcomp.set_offload_atlas_anchor(None);
                let _ = dcomp.commit();
            }
            window.surface = None;
            window.backdrop_surface = None;
            window.persistent_target.drop_texture();
            window.dcomp = None;
            window.backdrop_color = None;
            window.last_presented_geom = None;
        }
        // 注入点在释放之后：测试覆盖的是真实失败留下的空 surface，而不是早退。
        #[cfg(test)]
        self.inject_rebuild_failure()?;
        let device = request_dx12_device()?;
        self.attempt_adapter = Some(device.adapter_info().clone());
        let generation = self.install_device_callback(&device);
        let prefer_flip_sequential = self.show_windows && !device.adapter_info().fallback;
        let mut staged: Vec<StagedWindowPresentation> = Vec::with_capacity(self.windows.len());
        for key in self.windows.keys().copied().collect::<Vec<_>>() {
            let hwnd = self.windows[&key].hwnd();
            let (w, h) = client_size(hwnd)?;
            let dcomp = DCompWindowState::new(hwnd, w, h)?;
            let surface_config = resolve_window_surface_config(
                &device,
                hwnd,
                self.color_track,
                w,
                h,
                SurfaceAlphaMode::Opaque,
            );
            let (backdrop, backdrop_cfg, surface, config) =
                create_window_surfaces(&device, &dcomp, surface_config, prefer_flip_sequential)
                    .map_err(SurfaceInitError::into_host_error)?;
            staged.push(StagedWindowPresentation {
                surface,
                backdrop_surface: backdrop,
                dcomp,
                backdrop_config: backdrop_cfg,
                surface_config: config,
                key,
            });
        }
        let first_config = staged[0].surface_config;
        let format = first_config.working_target_format();
        let target = target_config(format, first_config.width, first_config.height)?;
        let renderer = GpuRenderer::from_backend_device(device.clone(), target);
        // 全部窗口的 surface 都建好后才替换字段；失败时旧 device 仍在，但
        // 丢失信号会阻止任何旧 surface 的创建或呈现。
        self.adapter_is_warp = device.adapter_info().fallback;
        self.format = format;
        self.renderer = renderer;
        self.renderer_target = target;
        self.device = device;
        for entry in staged {
            let window = self
                .windows
                .get_mut(entry.key)
                .expect("the window stays live");
            window.dcomp = Some(entry.dcomp);
            window.backdrop_surface = Some(entry.backdrop_surface);
            window.backdrop_config = entry.backdrop_config;
            window.surface = Some(entry.surface);
            window.surface_config = entry.surface_config;
            window.surface_needs_present = true;
        }
        // 新设备上的呈现从完整帧重建：丢弃旧的绘制记录，下一次准备按整个
        // 客户区回退并计数（ADR-0042 的设备创建/恢复规则）。
        for window in self.windows.values_mut() {
            window.paint.invalidate();
            window.persistent_target.drop_texture();
            window.paint_region = false;
        }
        self.device_generation = generation;
        Ok(())
    }

    pub(super) fn ensure_surface(&mut self, window: &mut WindowHost) -> Result<bool, HostError> {
        let (width, height) = client_size(window.hwnd())?;
        self.ensure_surface_for_size(window, width, height)
    }

    /// 确保窗口主交换链已按目标物理尺寸就绪。
    ///
    /// 返回 `Ok(true)` 表示表面已可用于本帧绘制；返回 `Ok(false)` 表示遭遇可恢复设备丢失或恢复挂起，
    /// 已标记 `window.paint_requested` 与 `LossPhase::Pending`，由外层 `with_window` 统一驱动设备重建。
    pub(super) fn ensure_surface_for_size(
        &mut self,
        window: &mut WindowHost,
        width: u32,
        height: u32,
    ) -> Result<bool, HostError> {
        if width == 0 || height == 0 {
            return Ok(true);
        }
        window.staged_resize_frame = None;
        let max_dim = self.device.capabilities().max_texture_dimension_2d;
        if window.surface.is_none() {
            self.reject_latched_loss()?;
            if !self.can_create_surface() {
                window.paint_requested = true;
                if self.loss_phase != LossPhase::Pending && self.loss.is_lost() {
                    self.loss_phase = LossPhase::Pending;
                }
                return Ok(false);
            }
            self.device.drain_gpu_queue(5_000);
            window.offload.clear(window.dcomp.as_ref());
            if let Some(dcomp) = window.dcomp.as_ref() {
                let _ = dcomp.set_content_swap_chain(None);
                let _ = dcomp.set_backdrop_swap_chain(None);
                let _ = dcomp.set_offload_atlas_anchor(None);
                let _ = dcomp.commit();
            }
            window.backdrop_surface = None;
            window.dcomp = None;
            window.backdrop_color = None;
            let dcomp = DCompWindowState::new(window.hwnd(), width, height)?;
            let (cfg_w, cfg_h) = if window.in_size_move {
                (bucket_512(width, max_dim), bucket_512(height, max_dim))
            } else {
                (width, height)
            };
            let prefer_flip_sequential = self.show_windows && !self.adapter_is_warp;
            let surface_config = resolve_window_surface_config(
                &self.device,
                window.hwnd(),
                self.color_track,
                cfg_w,
                cfg_h,
                SurfaceAlphaMode::Opaque,
            );
            let (backdrop, backdrop_cfg, surface, config) = match create_window_surfaces(
                &self.device,
                &dcomp,
                surface_config,
                prefer_flip_sequential,
            ) {
                Ok(created) => created,
                Err(SurfaceInitError::DeviceLost(_)) => {
                    window.paint_requested = true;
                    self.surface_lost()?;
                    return Ok(false);
                }
                Err(SurfaceInitError::Other(err)) => return Err(err),
            };
            window.dcomp = Some(dcomp);
            window.backdrop_surface = Some(backdrop);
            window.backdrop_config = backdrop_cfg;
            window.surface = Some(surface);
            window.surface_config = config;
            window.surface_needs_present = true;
            window.last_presented_geom = None;
            return Ok(true);
        }
        let (want_w, want_h) = if window.in_size_move {
            // 拖拽缩放期间仅在客户区超出当前 512px 桶时才扩容重配，桶内 99% 帧零 `ResizeBuffers`！
            if width <= window.surface_config.width && height <= window.surface_config.height {
                return Ok(true);
            }
            (
                if width > window.surface_config.width {
                    bucket_512(width, max_dim)
                } else {
                    window.surface_config.width
                },
                if height > window.surface_config.height {
                    bucket_512(height, max_dim)
                } else {
                    window.surface_config.height
                },
            )
        } else {
            if window.surface_config.width == width && window.surface_config.height == height {
                return Ok(true);
            }
            (width, height)
        };
        let mut cfg = window.surface_config;
        cfg.width = want_w;
        cfg.height = want_h;
        window.surface_needs_present = true;
        window.last_presented_geom = None;
        window.persistent_target.invalidate();
        let device = self.device.clone();
        match self.current_surface_mut(window)?.configure(&device, cfg) {
            Ok(()) => {
                window.surface_config = cfg;
            }
            Err(GpuError::DeviceLost { .. }) => {
                window.paint_requested = true;
                self.surface_lost()?;
                return Ok(false);
            }
            Err(error) => return Err(HostError::Surface(error.to_string())),
        }
        if let Some(dcomp) = window.dcomp.as_ref() {
            dcomp.commit()?;
        }
        #[cfg(test)]
        {
            self.counters.resize_reconfigures += 1;
        }
        Ok(true)
    }

    pub(super) fn build_scene(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        width: u32,
        height: u32,
        snapshot_changed: bool,
    ) -> Result<Scene, HostError> {
        #[cfg(test)]
        {
            self.counters.scene_builds += 1;
        }
        // 安全：HWND 在窗口条目析构前有效。
        let dpi = unsafe { GetDpiForWindow(window.hwnd()) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let viewport = Viewport::new(width as f32 / scale, height as f32 / scale, scale)
            .map_err(HostError::Scene)?;
        if window.last_viewport != Some(viewport) {
            let scale_changed = viewport_scale_changed(window.last_viewport, viewport);
            window.last_viewport = Some(viewport);
            window.wheel.reset();
            if scale_changed {
                bump_env_generation(window);
            }
        }
        // 快照变化（增删、过滤、重排）也丢弃未应用的滚轮 residue。
        if snapshot_changed {
            window.wheel.reset();
        }
        // 在采集 `requested_scroll` 与悬停非指针环境签名之前按同一时间增量推进平滑滚动，
        // 保证两遍悬停收敛与滚动偏移采纳读到一致的本帧偏移与环境代际。
        let motion_now = Instant::now();
        let motion_delta = window
            .motion_clock
            .map(|previous| motion_now.saturating_duration_since(previous))
            .unwrap_or(Duration::ZERO);
        if !motion_delta.is_zero() && window.smooth_scroll.is_animating() {
            let updates = window.smooth_scroll.advance(motion_delta);
            apply_smooth_scroll_updates(window, updates);
        }
        // 同步 UIA 或编程聚焦触发的 `focus_visible` 跃迁，确保场景环境与悬停收敛签名一致。
        Self::sync_runtime_focus_visible(&self.runtime, window);
        let preserve_press = window.preserve_press_on_next_rebuild;
        let requested_scroll = window.scroll_offset;
        let kb_pressed = self.runtime.keyboard_pressed_node(Some(window.ctx));
        let mut saw_full_rebuild = false;
        let mut saw_geom_invalidation = false;
        let mut build_once = |host: &Self,
                              win: &mut WindowHost,
                              pass_delta: Option<&PresentationDelta>|
         -> Result<Scene, HostError> {
            let built = Scene::build_cached_with_delta(
                snapshot,
                pass_delta,
                viewport,
                &scene_env(
                    host,
                    win,
                    kb_pressed,
                    snapshot.appearance(),
                    high_contrast_colors,
                ),
                &win.interaction,
                &mut win.scene_cache,
            )
            .map_err(HostError::Scene)?;
            // 若试探 Pass 1 触发了保留树重建或任意布局/非增量动效重算，即使 Pass 2 表现为增量刷新，
            // 仍须使对应缓存失效；稳态 Tier-1C 纯视觉增量动画则保留 `last_geom_sync` 跳过 O(N) 几何回写。
            let built_stats = built.layout_stats();
            saw_full_rebuild |= built_stats.full_rebuilds() > 0;
            saw_geom_invalidation |= built_stats.full_rebuilds() > 0
                || built_stats.nodes_recomputed() > 0
                || (built.is_animating() && !built.is_incremental_patch());
            Ok(built)
        };
        let mut oscillation_to_record: Option<(
            zenui_render::HoverOscillationDiagnostic,
            u64,
            Point,
        )> = None;
        let mut scene = if let Some(point) = window.pointer
            && !window.in_size_move
            && window.scrollbar_drag.is_none()
        {
            let sig = window_non_pointer_env_sig(
                window,
                snapshot,
                self.direction,
                self.system_preferences,
                kb_pressed,
                self.icons.version(),
                self.images.version(),
            );
            let conv_key = HoverConvergenceKey::new(point, snapshot.revision(), viewport, sig);
            window.hover_convergence.unlock_if_key_differs(conv_key);
            // 未锁定当前静止点时，先按上一帧场景重命中指针位置，避免旧 hover 残留。
            let locked_hover = window.hover_convergence.locked_hover_for(conv_key);
            if locked_hover.is_none() {
                self.rehit_hover(window);
            }
            let saved_hovered = window.hovered;
            let initial_candidate = window.hovered;
            // 仅当锁定悬停明确为 `Some(None)` 且无按压目标时可严格证明 Pass 2 不可达；
            // `Some(Some(id))` 仍可能因 Pass 1 动画使目标失效而触发 Pass 2，须保留检查点以正确回滚。
            let motion_cp = if locked_hover != Some(None) || window.pressed.is_some() {
                Some(window.scene_cache.motion_checkpoint())
            } else {
                None
            };
            let mut convergence = std::mem::take(&mut window.hover_convergence);
            #[cfg(test)]
            let mut total_builds = 0usize;
            let host_ref: &Self = self;
            let first_result = convergence.resolve_with(
                conv_key,
                initial_candidate,
                |candidate, first_pass| {
                    #[cfg(test)]
                    {
                        total_builds += 1;
                    }
                    window.hovered = candidate;
                    refresh_interaction_paths(snapshot, window, kb_pressed);
                    if first_pass {
                        sync_motion_clock(window, motion_now, motion_delta);
                    } else if let Some(cp) = motion_cp.as_ref() {
                        window.scene_cache.restore_motion_checkpoint(cp.clone());
                    }
                    build_once(host_ref, window, first_pass.then_some(delta).flatten())
                },
                |built| host_ref.hover_hit_at(built, point),
                |built, node| host_ref.is_valid_hover_target(built, node),
            );
            window.hover_convergence = convergence;
            #[cfg(test)]
            {
                self.counters.scene_builds += total_builds.saturating_sub(1);
            }
            let mut outcome = match first_result {
                Ok(outcome) => outcome,
                Err(err) => {
                    window.hovered = saved_hovered;
                    refresh_interaction_paths(snapshot, window, kb_pressed);
                    return Err(err);
                }
            };
            window.hovered = outcome.hovered;
            refresh_interaction_paths(snapshot, window, kb_pressed);
            let mut active_sig = sig;

            // 对最终候选场景统一复核 capture-based 按压目标（覆盖第 1 遍、第 2 遍、锁定与自隐藏回退）：
            // 若按压目标已失效，清除 `window.pressed` 并回滚至帧初 `motion_cp` 执行至多一次有界悬停再收敛，
            // 确保 `:active`、`:hover` 与 Presence 完成事实严格一致且绝不丢失完成事件。
            if self.is_press_cleared(window, &outcome.scene, point, !preserve_press) {
                let saved_after_first = window.hovered;
                window.pressed = None;
                let post_sig = window_non_pointer_env_sig(
                    window,
                    snapshot,
                    self.direction,
                    self.system_preferences,
                    kb_pressed,
                    self.icons.version(),
                    self.images.version(),
                );
                let post_key =
                    HoverConvergenceKey::new(point, snapshot.revision(), viewport, post_sig);
                window.hover_convergence.unlock_if_key_differs(post_key);
                let post_candidate = self.hover_hit_at(&outcome.scene, point);
                let mut post_conv = std::mem::take(&mut window.hover_convergence);
                #[cfg(test)]
                let mut post_builds = 0usize;
                let host_ref: &Self = self;
                let post_result = post_conv.resolve_with(
                    post_key,
                    post_candidate,
                    |candidate, _first_pass| {
                        #[cfg(test)]
                        {
                            post_builds += 1;
                        }
                        window.hovered = candidate;
                        refresh_interaction_paths(snapshot, window, kb_pressed);
                        if let Some(cp) = motion_cp.as_ref() {
                            window.scene_cache.restore_motion_checkpoint(cp.clone());
                        }
                        build_once(host_ref, window, None)
                    },
                    |built| host_ref.hover_hit_at(built, point),
                    |built, node| host_ref.is_valid_hover_target(built, node),
                );
                window.hover_convergence = post_conv;
                #[cfg(test)]
                {
                    self.counters.scene_builds += post_builds;
                }
                outcome = match post_result {
                    Ok(post_outcome) => post_outcome,
                    Err(err) => {
                        window.hovered = saved_after_first;
                        refresh_interaction_paths(snapshot, window, kb_pressed);
                        return Err(err);
                    }
                };
                window.hovered = outcome.hovered;
                refresh_interaction_paths(snapshot, window, kb_pressed);
                active_sig = post_sig;
            }

            if let Some(diag) = outcome.oscillation {
                oscillation_to_record = Some((diag, active_sig, point));
            }
            outcome.scene
        } else {
            if !window.in_size_move {
                window.hover_convergence.reset();
            }
            if window.scrollbar_drag.is_some() {
                window.hovered = None;
            }
            refresh_interaction_paths(snapshot, window, kb_pressed);
            sync_motion_clock(window, motion_now, motion_delta);
            build_once(self, window, delta)?
        };
        // 仅在收敛提交的最终场景上采用滚动偏移，杜绝被丢弃的试探 Pass 污染宿主滚动状态与环境代际。
        adopt_scroll_offset(window, &scene, requested_scroll);
        adopt_container_offsets(window, &scene);
        window.smooth_scroll.retain_containers(|target| {
            scene
                .scroll_container(target)
                .map(|container| (container.offset(), container.max_offset()))
        });
        if let Some((diag, active_sig, point)) = oscillation_to_record {
            let settled_sig = window_non_pointer_env_sig(
                window,
                snapshot,
                self.direction,
                self.system_preferences,
                kb_pressed,
                self.icons.version(),
                self.images.version(),
            );
            if settled_sig != active_sig {
                window
                    .hover_convergence
                    .rekey_lock(HoverConvergenceKey::new(
                        point,
                        snapshot.revision(),
                        viewport,
                        settled_sig,
                    ));
            }
            self.push_diagnostic(HostDiagnostic::hover_oscillation_diagnostic(
                Some(window.ctx.key()),
                diag,
            ));
        }
        // 场景定稿前先同步闪烁定时器与光标可见性，确保焦点切换/选区折叠/禁闪在当前帧立刻可见。
        self.sync_caret_blink_timer(window, snapshot);
        // 组合期间与后台失焦窗口均不绘制 caret，闪烁只在激活窗口的非组合折叠编辑态生效。
        let composing = focused_composition(snapshot);
        scene.set_caret_visible(window.caret_visible && window.window_focused && !composing);
        let stats = scene.layout_stats();
        if saw_full_rebuild
            || saw_geom_invalidation
            || stats.nodes_recomputed() > 0
            || stats.full_rebuilds() > 0
            || (scene.is_animating() && !scene.is_incremental_patch())
        {
            window.last_geom_sync = None;
        }
        // 本次构建丢弃了保留布局：delta 断档、缺失或首次构建，绘制记录无法
        // 逐元素证明与已应用帧对应。即使最终场景是后续增量构建（例如输入
        // 路径先构建了一次），下一次呈现也按整个客户区回退（ADR-0042）。
        if saw_full_rebuild {
            window.paint.invalidate();
            window.persistent_target.invalidate();
        }
        Ok(scene)
    }

    /// 构建场景，并在需要时把聚焦元素、caret 或 selection 显露到视口内。
    ///
    /// 先在当前偏移构建一次，再从这份已提交场景取显露目标：caret 优先于
    /// selection，selection 优先于元素边框盒；容器链由内到外、逐轴最小移动，
    /// 夹到各自内容范围。第一遍用了元素边框且重建后出现 caret 几何时才做
    /// 第二遍，最多两次重建。模态作用域打开时以 topmost 根为上界；背景目标
    /// 不产生变化。显露不是滚轮输入，改变偏移时丢弃滚轮 residue。
    pub(super) fn build_scene_with_reveal(
        &mut self,
        window: &mut WindowHost,
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        width: u32,
        height: u32,
        snapshot_changed: bool,
    ) -> Result<Scene, HostError> {
        let mut scene =
            self.build_scene(window, snapshot, delta, width, height, snapshot_changed)?;
        // 组件能力的显式滚动目标优先于焦点显露；两者都只在已提交快照里
        // 解析，目标失效时不做任何回退。
        let explicit = window.reveal_node.take();
        if explicit.is_none() && !window.reveal_requested {
            return Ok(scene);
        }
        window.reveal_requested = false;
        let target = explicit.or_else(|| snapshot.focus());
        let Some(target) = target else {
            return Ok(scene);
        };
        let boundary = self
            .runtime
            .topmost_modal_root_in(window.ctx)
            .ok()
            .flatten();
        let used_caret = scene.caret(target).is_some();
        let allow_smooth = !used_caret;
        let changes = scene.scroll_offsets_to_reveal_within(target, boundary);
        if !self.apply_reveal_offsets(window, &scene, changes, allow_smooth) {
            return Ok(scene);
        }
        scene = self.build_scene(window, snapshot, None, width, height, false)?;
        if !used_caret && scene.caret(target).is_some() {
            let changes = scene.scroll_offsets_to_reveal_within(target, boundary);
            if self.apply_reveal_offsets(window, &scene, changes, false) {
                scene = self.build_scene(window, snapshot, None, width, height, false)?;
            }
        }
        Ok(scene)
    }
}

/// 新 viewport 是否改变了 Window scale。
///
/// 纯尺寸变化（resize）只重建逻辑视口；只有 scale 变化才推进环境代际，
/// 因为那意味着同一逻辑尺寸对应了不同的物理像素。
pub(super) fn viewport_scale_changed(previous: Option<Viewport>, next: Viewport) -> bool {
    previous.is_none_or(|last| last.scale() != next.scale())
}

/// 把场景动画时钟推进到此刻。
///
/// 时钟只影响动画中间帧；空闲窗口不保留同步时刻，推进因此不改变任何绘制
/// 属性。两次构建之间按真实经过时间推进，场景按真实时间呈现过渡与循环动画。
fn sync_motion_clock(window: &mut WindowHost, now: Instant, delta: Duration) {
    if !delta.is_zero() {
        window.scene_cache.advance(delta);
    }
    window.motion_clock = Some(now);
}

/// 第一遍场景与需要随后结算的行窗口目标。
pub(super) struct PendingScene {
    pub(super) scene: Scene,
    pub(super) row_windows: PendingRowWindows,
}

pub(super) fn target_config(
    format: TextureFormat,
    width: u32,
    height: u32,
) -> Result<RenderTargetConfig, HostError> {
    let width = u16::try_from(width)
        .map_err(|_| HostError::Surface(String::from("the surface is wider than 65535 pixels")))?;
    let height = u16::try_from(height)
        .map_err(|_| HostError::Surface(String::from("the surface is taller than 65535 pixels")))?;
    RenderTargetConfig::new(format, width, height).map_err(HostError::Render)
}
