//! 滚轮、滚动条与行窗口。
//!
//! 负责滚轮累积与取整、滚动条 thumb 拖动与轨道翻页、键盘翻页与显露，
//! 以及行带几何到窗口化 `For` 挂载窗口的换算。滚动只改宿主偏移并推进窗口
//! 环境代际，不提交运行时快照。

use super::*;

use crate::host::accessibility::{ScrollCommand, ScrollStep};
use crate::host::gpu::PendingScene;
use zenui_runtime::ScrollRequestKind;

impl Host {
    /// 在第一遍场景之后应用批量行窗口，返回最终要呈现的场景。
    ///
    /// 行带目标与运行时当前请求相同（或没有窗口化 `For`）时直接复用第一遍
    /// 场景，不刷新、不建第二遍。任一 band 变化时用运行时的新快照重建第二遍；
    /// 批次被拒绝时保留第一遍场景并把错误报告给调用方。
    ///
    /// 聚焦行超过一行 grace 要离开窗口时，先用仍存活的旧结构完成 blur 并
    /// 取消组合（ADR-0011），已卸载节点不再派发事件。blur 处理器是用户代码，
    /// 可能已经改写树或行带几何；第一遍批次因此失效时用新快照重建并只重试
    /// 一次，而不是把一次正常滚动变成宿主错误。
    pub(super) fn apply_row_windows(
        &mut self,
        window: &mut WindowHost,
        snapshot: &mut PresentationSnapshot,
        pending: PendingScene,
        target_size: (u32, u32),
    ) -> Result<Scene, HostError> {
        let PendingScene {
            mut scene,
            row_windows,
        } = pending;
        if row_windows.is_empty() {
            return Ok(scene);
        }
        let focus_leaves = {
            snapshot.focus().is_some_and(|focused| {
                let Some(element) = scene.node(focused) else {
                    return false;
                };
                // 行带顶端与元素都使用未平移的内容坐标；叠加窗口根偏移会把
                // 嵌套容器里的行带到错误的行号。
                let content_y = element.content_rect().y;
                row_windows.bands.iter().any(|(key, request)| {
                    let Some(band) = scene.row_bands().iter().find(|band| band.key() == *key)
                    else {
                        return false;
                    };
                    row_containing(*band, content_y).is_some_and(|row| {
                        row + 1 < request.first() || row > request.first() + request.count()
                    })
                })
            })
        };
        let mut blurred = false;
        if focus_leaves {
            match self.runtime.blur_in(window.ctx) {
                // blur 的处理器与 flush/刷新错误都在报告里，转成可恢复诊断；
                // 只有重入、WrongRuntime 与 Stale 这类调用级拒绝仍升级成
                // 宿主错误。
                Ok(report) => self.surface_report(Some(window.ctx.key()), &report),
                Err(error) => {
                    // 窗口在消息派发中被关闭：没有可 blur 的树，条目马上移除。
                    if matches!(error, WindowError::Stale) && !self.runtime.window_alive(window.ctx)
                    {
                        return Ok(scene);
                    }
                    return Err(HostError::WindowState(error));
                }
            }
            self.cancel_compositions(window)?;
            blurred = true;
        }
        let mut refreshed = false;
        let report = match self.runtime.set_row_windows(window.ctx, &row_windows.bands) {
            Ok(report) => report,
            // activation 已经结束：`settle_requests` 关闭窗口树之后，原生
            // 条目要到下一次 `sync_windows` 才移除。这一帧保留场景，不再
            // 为死窗口跑结构 turn，直到宿主销毁 HWND。
            Err(WindowError::Stale) if !self.runtime.window_alive(window.ctx) => return Ok(scene),
            // blur 改变了树：第一遍场景与批次都可能失效，焦点已经清除，
            // 不再 blur；用新快照重建第一遍并重试一次。
            Err(WindowError::Stale) if blurred => {
                let update = self
                    .runtime
                    .presentation_update_of(window.ctx)
                    .map_err(HostError::Snapshot)?;
                let delta = update.delta().cloned();
                *snapshot = update.into_snapshot();
                let (width, height) = target_size;
                if width == 0 || height == 0 {
                    return Ok(scene);
                }
                scene = self.build_scene_with_reveal(
                    window,
                    snapshot,
                    delta.as_ref(),
                    width,
                    height,
                    false,
                )?;
                refreshed = true;
                let retry = pending_row_windows(&scene);
                if retry.is_empty() {
                    return Ok(scene);
                }
                match self.runtime.set_row_windows(window.ctx, &retry.bands) {
                    Ok(report) => report,
                    Err(error @ (WindowError::WrongRuntime | WindowError::DuplicateRowBand)) => {
                        return Err(HostError::WindowState(error));
                    }
                    // 运行时已经回滚请求；宿主保留旧窗口并继续运行。
                    Err(error) => {
                        return self.recover_row_window_failure(
                            window,
                            snapshot,
                            scene,
                            target_size,
                            error,
                        );
                    }
                }
            }
            // 运行时已经回滚请求；行工厂拒绝新窗口不是致命会话错误。
            Err(error @ (WindowError::WrongRuntime | WindowError::DuplicateRowBand)) => {
                return Err(HostError::WindowState(error));
            }
            Err(error) => {
                return self.recover_row_window_failure(
                    window,
                    snapshot,
                    scene,
                    target_size,
                    error,
                );
            }
        };
        // 结构 turn 的 typed fault（绑定读取失败、cleanup panic、被拒绝的
        // staging 写入）属于报告；宿主记录为可恢复诊断，不升级成会话错误。
        self.surface_report(Some(window.ctx.key()), &report);
        if !report.changed() && (!blurred || refreshed) {
            // 未变化的批次复用第一遍；重试路径的第一遍已经来自 blur 后的
            // 新快照，不需要再为焦点清除建一遍。
            return Ok(scene);
        }
        // 结构 turn 已经提交新窗口；快照与第二遍场景都来自新版本。
        let update = self
            .runtime
            .presentation_update_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let delta = update.delta().cloned();
        *snapshot = update.into_snapshot();
        let (width, height) = target_size;
        if width == 0 || height == 0 {
            // 零尺寸没有可呈现的几何；保留第一遍场景直到尺寸恢复。
            return Ok(scene);
        }
        self.build_scene_with_reveal(window, snapshot, delta.as_ref(), width, height, false)
    }

    /// 行窗口批次可恢复地失败：保留已提交场景并记录诊断。
    ///
    /// 运行时已经把请求回滚到旧窗口；宿主不把用户 factory 的失败升级成
    /// 会话错误。blur 或处理器写入可能已经改变树，第一遍场景用的快照过期
    /// 时用新快照重建第一遍，保证场景、快照与可访问性树来自同一版本。
    pub(super) fn recover_row_window_failure(
        &mut self,
        window: &mut WindowHost,
        snapshot: &mut PresentationSnapshot,
        scene: Scene,
        target_size: (u32, u32),
        error: WindowError,
    ) -> Result<Scene, HostError> {
        self.note_window_diagnostic(
            window.ctx.key(),
            format!("row window sync failed for {}: {error}", window.ctx.key()),
        );
        let update = self
            .runtime
            .presentation_update_of(window.ctx)
            .map_err(HostError::Snapshot)?;
        let delta = update.delta().cloned();
        let fresh = update.into_snapshot();
        if fresh == *snapshot {
            return Ok(scene);
        }
        *snapshot = fresh;
        let (width, height) = target_size;
        if width == 0 || height == 0 {
            return Ok(scene);
        }
        self.build_scene_with_reveal(window, snapshot, delta.as_ref(), width, height, false)
    }

    /// 滚动条按下：thumb 开始拖动并捕获指针，轨道点击向指针一侧翻一页。
    pub(super) fn scrollbar_pressed(
        &mut self,
        window: &mut WindowHost,
        bar: Scrollbar,
        point: Point,
        pointer_id: u32,
    ) -> Result<(), HostError> {
        // 上一次拖动只会在捕获丢失后留下；按下总是重新开始一次手势。
        window.scrollbar_drag = None;
        // 旋转/缩放容器内的滚动条按下与翻页必须在容器本地边框盒坐标系下完成。
        let (active_bar, active_point) = window
            .scene
            .as_ref()
            .and_then(|scene| {
                let local_bar = scene.local_scrollbar(bar.container(), bar.axis())?;
                let local_point = scene.scrollbar_local_point(bar.container(), point)?;
                Some((local_bar, local_point))
            })
            .unwrap_or((bar, point));
        let thumb = active_bar.thumb();
        if thumb.contains(active_point) {
            // 按下 thumb 立即取消该容器正在进行的平滑过渡，防止定时器在拖动前继续移位。
            window.smooth_scroll.cancel(bar.container());
            // 捕获指针：拖动离开轨道后松开仍回到本窗口。
            // 安全：捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
            // 在禁止重入的窗口里调用 SetCapture。
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
            let grab = match active_bar.axis() {
                ScrollAxis::Vertical => active_point.y - thumb.y,
                ScrollAxis::Horizontal => active_point.x - thumb.x,
            };
            window.scrollbar_drag = Some(ScrollbarDrag {
                target: bar.container(),
                axis: bar.axis(),
                grab,
                scrolled: false,
                pointer_id,
                drag_env_generation: window.env_generation,
            });
            return Ok(());
        }
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let Some(container) = scene.scroll_container(bar.container()).copied() else {
            return Ok(());
        };
        let axis = bar.axis();
        let rtl = scene.direction().is_rtl();
        let max = container.axis_max(axis);
        if max == 0 {
            return Ok(());
        }
        let page = page_for(container.viewport_extent(axis));
        let current = current_container_offset(window, bar.container(), &container);
        let base = window
            .smooth_scroll
            .target_offset(bar.container())
            .unwrap_or(current);
        let axis_off = axis_offset(base, axis);
        // RTL 水平轴的 thumb 随偏移向左移动：指针在 thumb 左侧才是正向。
        let forward = match axis {
            ScrollAxis::Vertical => active_point.y >= thumb.y,
            ScrollAxis::Horizontal if rtl => active_point.x < thumb.x,
            ScrollAxis::Horizontal => active_point.x >= thumb.x,
        };
        let target_axis = if forward {
            axis_off.saturating_add(page)
        } else {
            axis_off.saturating_sub(page)
        }
        .clamp(0, max);
        let wanted = with_axis_offset(base, axis, target_axis);
        let dest =
            scene.snap_offset_for(bar.container(), base, wanted, SnapScrollKind::Directional);
        let reduced_motion = self.system_preferences.reduced_motion();
        Self::apply_scroll_target_with(
            window,
            bar.container(),
            container,
            current,
            dest,
            true,
            true,
            reduced_motion,
        );
        Ok(())
    }

    /// thumb 拖动：按指针位置换算夹取后的偏移，不重新评估元素按压。
    pub(super) fn drag_scrollbar(
        &mut self,
        window: &mut WindowHost,
        point: Point,
    ) -> Result<(), HostError> {
        let Some(drag) = window.scrollbar_drag else {
            return Ok(());
        };
        let resolved = window.scene.as_ref().and_then(|scene| {
            let (bar, local_point) =
                if let Some(local_bar) = scene.local_scrollbar(drag.target, drag.axis) {
                    let local_pt = scene.scrollbar_local_point(drag.target, point)?;
                    (local_bar, local_pt)
                } else {
                    let fallback =
                        scene.scrollbars().iter().copied().find(|bar| {
                            bar.container() == drag.target && bar.axis() == drag.axis
                        })?;
                    (fallback, point)
                };
            let container = *scene.scroll_container(drag.target)?;
            Some((bar, local_point, container, scene.direction().is_rtl()))
        });
        let Some((bar, local_point, container, rtl)) = resolved else {
            self.end_scrollbar_drag(window);
            return Ok(());
        };
        let max = container.axis_max(drag.axis);
        if max == 0 {
            self.end_scrollbar_drag(window);
            return Ok(());
        }
        let pointer = match drag.axis {
            ScrollAxis::Vertical => local_point.y,
            ScrollAxis::Horizontal => local_point.x,
        };
        let Some(value) =
            scrollbar_drag_offset(bar.track(), bar.thumb(), drag.grab, pointer, max, drag.axis)
        else {
            return Ok(());
        };
        // RTL 水平轴的抓取位置从右端起算，拖动落点整体镜像。
        let target_axis = if drag.axis == ScrollAxis::Horizontal && rtl {
            max - value
        } else {
            value
        };
        let current = current_container_offset(window, drag.target, &container);
        let next = with_axis_offset(current, drag.axis, target_axis);
        window.hovered = None;
        window.smooth_scroll.cancel(drag.target);
        if next != current {
            self.scroll_container_to(window, drag.target, next);
            if let Some(active_drag) = window.scrollbar_drag.as_mut() {
                active_drag.drag_env_generation = window.env_generation;
            }
        }
        Ok(())
    }

    /// 结束 thumb 拖动并安排释放捕获；若容器启用了 `scroll-snap-type`，在松手时就近吸附。
    pub(super) fn end_scrollbar_drag(&mut self, window: &mut WindowHost) -> bool {
        let Some(drag) = window.scrollbar_drag.take() else {
            return false;
        };
        let mut snapped = false;
        if let Some((container, current, dest)) = window.scene.as_ref().and_then(|scene| {
            let container = scene.scroll_container(drag.target).copied()?;
            if !container.scroll_snap_type().is_active() {
                return None;
            }
            let current = current_container_offset(window, drag.target, &container);
            let dest =
                scene.snap_offset_for(drag.target, current, current, SnapScrollKind::Endpoint);
            (dest != current).then_some((container, current, dest))
        }) {
            let reduced_motion = self.system_preferences.reduced_motion();
            Self::apply_scroll_target_with(
                window,
                drag.target,
                container,
                current,
                dest,
                true,
                true,
                reduced_motion,
            );
            snapped = true;
        }
        if !snapped
            && drag.scrolled
            && let Some(node) = drag.target
        {
            queue_scroll_event(window, node, false, true);
        }
        crate::host::accessibility::flush_deferred_accessibility(&self.runtime, window);
        window.release_capture = true;
        window.paint_requested = true;
        true
    }

    /// 异常中断 thumb 拖动（取消、失焦、捕获丢失或进入菜单）：排入 `scrollend` 并补发无障碍树。
    pub(super) fn abort_scrollbar_drag(&self, window: &mut WindowHost) -> bool {
        abort_scrollbar_drag_with(&self.runtime, window)
    }

    /// 接收组件能力的滚动请求。
    ///
    /// 显露请求成为下一次场景构建的显露目标；`To`/`By` 请求按上一帧场景的
    /// 容器范围夹取后立即写入宿主偏移。请求由运行时按树保存，取走即清空；
    /// 目标不属于该窗口、已卸载或不是滚动容器时静默丢弃。显式请求优先于
    /// 同一 turn 的自动焦点显露与滚轮 residue。
    pub(super) fn accept_scroll_requests(&mut self, key: &'static str) {
        let Some(ctx) = self.windows.get(key).map(|window| window.ctx) else {
            return;
        };
        let Ok(requests) = self.runtime.take_scroll_requests_of(ctx) else {
            return;
        };
        if requests.is_empty() {
            return;
        }
        let reduced_motion = self.system_preferences.reduced_motion();
        let Some(window) = self.windows.get_mut(key) else {
            return;
        };
        for request in requests {
            let target = request.target();
            match request.kind() {
                ScrollRequestKind::Reveal => {
                    window.reveal_node = Some(target);
                    window.reveal_requested = false;
                }
                ScrollRequestKind::To { x, y } => {
                    Self::apply_ref_scroll(
                        window,
                        target,
                        ScrollOffset::new(x, y),
                        None,
                        reduced_motion,
                    );
                }
                ScrollRequestKind::By { dx, dy } => {
                    Self::apply_ref_scroll(
                        window,
                        target,
                        ScrollOffset::ZERO,
                        Some((dx, dy)),
                        reduced_motion,
                    );
                }
                // 未来意图由新宿主按同一条 seam 扩展；旧宿主静默忽略。
                _ => {}
            }
        }
        window.paint_requested = true;
    }

    /// 结算排队中的滚动请求；窗口从借出状态回到映射后调用。
    ///
    /// `surface_report` 在 `with_window` 借出当前窗口期间运行，此时按窗口
    /// 遍历映射会漏掉产生请求的窗口；请求标记延后到这里统一取走。
    pub(super) fn drain_scroll_requests(&mut self) {
        if !std::mem::take(&mut self.scroll_requests_pending) {
            return;
        }
        let keys: Vec<&'static str> = self.windows.keys().copied().collect();
        for key in keys {
            self.accept_scroll_requests(key);
        }
    }

    /// 把引用滚动命令落到元素容器：`To` 使用给定落点，`By` 相对当前偏移。
    ///
    /// 目标不是当前场景里的滚动容器时静默丢弃；落点按容器最大偏移逐轴夹取。
    /// 还没有任何场景时（首次绘制前）先写入请求偏移，下一次场景构建按真实
    /// 容器范围夹取，非容器目标随后被偏移表的存活项清理丢弃。
    fn apply_ref_scroll(
        window: &mut WindowHost,
        target: NodeId,
        destination: ScrollOffset,
        delta: Option<(i32, i32)>,
        reduced_motion: bool,
    ) {
        let Some(scene) = window.scene.as_ref() else {
            let current = window
                .container_offsets
                .get(&target)
                .copied()
                .unwrap_or(ScrollOffset::ZERO);
            let wanted = match delta {
                Some((dx, dy)) => ScrollOffset::new(
                    current.x().saturating_add(dx),
                    current.y().saturating_add(dy),
                ),
                None => destination,
            };
            let offset = ScrollOffset::new(wanted.x().max(0), wanted.y().max(0));
            window.smooth_scroll.cancel(Some(target));
            if offset != current {
                Self::apply_container_offset(window, Some(target), offset, true);
            }
            return;
        };
        let Some(container) = scene.scroll_container(Some(target)).copied() else {
            return;
        };
        let current = current_container_offset(window, Some(target), &container);
        let base = window
            .smooth_scroll
            .target_offset(Some(target))
            .unwrap_or(current);
        let (wanted, kind) = match delta {
            Some((dx, dy)) => (
                ScrollOffset::new(base.x().saturating_add(dx), base.y().saturating_add(dy)),
                SnapScrollKind::Directional,
            ),
            None => (destination, SnapScrollKind::Endpoint),
        };
        let dest = scene.snap_offset_for(Some(target), base, wanted, kind);
        Self::apply_scroll_target_with(
            window,
            Some(target),
            container,
            current,
            dest,
            true,
            true,
            reduced_motion,
        );
    }

    /// 统一落地滚动目标：按容器 `scroll-behavior` 与 `reduced_motion` 决定立即写入或启动平滑过渡。
    ///
    /// 返回 `true` 表示宿主当前渲染偏移已经同步发生变化。
    #[allow(clippy::too_many_arguments)]
    fn apply_scroll_target_with(
        window: &mut WindowHost,
        target: Option<NodeId>,
        container: ScrollContainer,
        current: ScrollOffset,
        dest: ScrollOffset,
        allow_smooth: bool,
        reset_wheel: bool,
        reduced_motion: bool,
    ) -> bool {
        if allow_smooth
            && container.scroll_behavior() == ScrollBehaviorVal::Smooth
            && !reduced_motion
        {
            if let Some(immediate) = window.smooth_scroll.start(target, current, dest, false) {
                if immediate != current {
                    Self::apply_container_offset(window, target, immediate, reset_wheel);
                    return true;
                }
                return false;
            }
            // 空闲窗口的 `ensure_scene` 可能留下陈旧的 `motion_clock`；首次启动平滑过渡且尚未
            // 运行动画定时器时清空它，避免首帧被启动前的空闲耗时提前吞掉。
            if !window.is_motion_scheduled() {
                window.motion_clock = None;
            }
            window.reveal_requested = false;
            window.reveal_node = None;
            if reset_wheel {
                window.wheel.reset();
            }
            window.preserve_press_on_next_rebuild = true;
            window.paint_requested = true;
            return false;
        }
        window.smooth_scroll.cancel(target);
        if dest != current {
            Self::apply_container_offset(window, target, dest, reset_wheel);
            true
        } else {
            false
        }
    }

    /// 显式滚动落点：丢弃待决显露与滚轮 residue，保留 capture-based 按压目标。
    #[cfg(test)]
    pub(super) fn explicit_scroll(&mut self, window: &mut WindowHost, offset: i32) {
        self.scroll_container_to_with(window, None, ScrollOffset::new(0, offset));
    }

    /// 把某个滚动容器（`None` 是窗口根）显式移到给定偏移。
    ///
    /// 偏移由调用方按当前内容范围夹取；变化时推进环境代际并请求重绘。
    /// 显式滚动清除待决显露与滚轮 residue，保留 capture-based 按压目标。
    pub(super) fn scroll_container_to(
        &mut self,
        window: &mut WindowHost,
        target: Option<NodeId>,
        offset: ScrollOffset,
    ) {
        self.scroll_container_to_with(window, target, offset);
    }

    /// 滚动落点本体；滚轮默认动作传 `false`，避免清掉仍需累积的 residue。
    fn scroll_container_to_with(
        &mut self,
        window: &mut WindowHost,
        target: Option<NodeId>,
        offset: ScrollOffset,
    ) {
        window.smooth_scroll.cancel(target);
        Self::apply_container_offset(window, target, offset, true);
    }

    fn apply_container_offset(
        window: &mut WindowHost,
        target: Option<NodeId>,
        offset: ScrollOffset,
        reset_wheel: bool,
    ) {
        let Some(node) = target else {
            let max = window.scene.as_ref().map_or(0, Scene::max_scroll_offset);
            window.reveal_requested = false;
            window.reveal_node = None;
            if reset_wheel {
                window.wheel.reset();
            }
            set_scroll_offset(window, offset.y().clamp(0, max));
            window.preserve_press_on_next_rebuild = true;
            window.paint_requested = true;
            return;
        };
        let current = window
            .container_offsets
            .get(&node)
            .copied()
            .unwrap_or(ScrollOffset::ZERO);
        if current == offset {
            return;
        }
        window.container_offsets.insert(node, offset);
        if let Some(drag) = window.scrollbar_drag.as_mut()
            && drag.target == Some(node)
        {
            drag.scrolled = true;
            queue_scroll_event(window, node, true, false);
        } else {
            queue_scroll_event(window, node, true, true);
        }
        window.reveal_requested = false;
        window.reveal_node = None;
        if reset_wheel {
            window.wheel.reset();
        }
        bump_env_generation(window);
        window.preserve_press_on_next_rebuild = true;
        window.paint_requested = true;
    }

    /// 一次滚轮事件：先把 typed wheel 路由给指针下的元素，未被消费时按
    /// ADR-0010 累积、取整、沿滚动链应用；正向 notch 减小垂直偏移。
    pub(super) fn wheel_scrolled(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        if !self.window_accepts_host_input(window) {
            return Ok(());
        }
        let delta = ((wparam.0 >> 16) as u16) as i16;
        if delta == 0 {
            return Ok(());
        }
        let point = wheel_point(window, lparam);
        if self.dispatch_wheel_event(
            window,
            WheelDelta::new(0.0, f32::from(delta) / 120.0),
            point,
        )? {
            self.apply_wheel_delta(window, point, delta)?;
        }
        Ok(())
    }

    /// 水平滚轮：先路由 typed 事件；未被消费时按滚动链滚动可水平滚动的容器。
    pub(super) fn horizontal_wheel_scrolled(
        &mut self,
        window: &mut WindowHost,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<(), HostError> {
        if !self.window_accepts_host_input(window) {
            return Ok(());
        }
        let delta = ((wparam.0 >> 16) as u16) as i16;
        if delta == 0 {
            return Ok(());
        }
        let point = wheel_point(window, lparam);
        if self.dispatch_wheel_event(
            window,
            WheelDelta::new(f32::from(delta) / 120.0, 0.0),
            point,
        )? {
            self.apply_horizontal_wheel_delta(window, point, delta)?;
        }
        Ok(())
    }

    /// 宿主垂直滚轮默认动作：沿指针下的滚动链由内到外应用。
    ///
    /// 链上每个容器先滚到自己的边界，剩余距离交给下一个；overlay 链不含
    /// 窗口根。全部距离都应用时保留滚轮 residue；任一容器夹取或链耗尽时
    /// 丢弃未应用距离，避免下一次反向滚动先补掉幻影偏移。
    pub(super) fn apply_wheel_delta(
        &mut self,
        window: &mut WindowHost,
        point: Point,
        delta: i16,
    ) -> Result<(), HostError> {
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let chain = scene.scroll_chain_at_axis(point, ScrollAxis::Vertical);
        if chain.is_empty() {
            window.wheel.reset();
            return Ok(());
        }
        // 滚轮事件立即取消滚动链上所有接受垂直滚动容器的在途平滑过渡（含边界零位移或亚 notch 累积）。
        let mut cancel_targets: Vec<Option<NodeId>> = Vec::new();
        for &target in &chain {
            if scene
                .scroll_container(target)
                .is_some_and(|c| c.accepts_vertical())
            {
                cancel_targets.push(target);
            }
        }
        let page = page_step(Some(scene));
        let step = window.wheel.step(i32::from(delta), page);
        if step == 0 {
            for target in cancel_targets {
                window.smooth_scroll.cancel(target);
            }
            return Ok(());
        }
        let mut remaining = -step;
        let mut snapped_any = false;
        let mut changes: Vec<(Option<NodeId>, ScrollOffset)> = Vec::new();
        for target in chain {
            if remaining == 0 {
                break;
            }
            let Some(container) = scene.scroll_container(target).copied() else {
                continue;
            };
            if !container.accepts_vertical() {
                continue;
            }
            let max = container.max_offset().y();
            if max == 0 {
                continue;
            }
            let current = current_container_offset(window, target, &container);
            let raw_y = (current.y() + remaining).clamp(0, max);
            // 容器已贴边且该方向无法继续移动时直接把残余交由外层，禁止反向吸附吞掉外层滚轮。
            if raw_y == current.y() {
                continue;
            }
            let raw_offset = ScrollOffset::new(current.x(), raw_y);
            let dest =
                scene.snap_offset_for(target, current, raw_offset, SnapScrollKind::Directional);
            if dest != current {
                if dest != raw_offset {
                    remaining = 0;
                    snapped_any = true;
                } else {
                    remaining -= raw_y - current.y();
                }
                changes.push((target, dest));
            }
        }
        let fully_applied = remaining == 0;
        for target in cancel_targets {
            window.smooth_scroll.cancel(target);
        }
        for (target, offset) in changes {
            Self::apply_container_offset(window, target, offset, false);
        }
        if !fully_applied || snapped_any {
            window.wheel.reset();
        }
        Ok(())
    }

    /// 宿主水平滚轮默认动作：沿指针下的滚动链由内到外应用。
    pub(super) fn apply_horizontal_wheel_delta(
        &mut self,
        window: &mut WindowHost,
        point: Point,
        delta: i16,
    ) -> Result<(), HostError> {
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let chain = scene.scroll_chain_at_axis(point, ScrollAxis::Horizontal);
        if chain.is_empty() {
            window.wheel.reset();
            return Ok(());
        }
        let mut cancel_targets: Vec<Option<NodeId>> = Vec::new();
        for &target in &chain {
            if scene
                .scroll_container(target)
                .is_some_and(|c| c.accepts_horizontal())
            {
                cancel_targets.push(target);
            }
        }
        let page = page_step(Some(scene));
        let step = window.wheel.step(i32::from(delta), page);
        if step == 0 {
            for target in cancel_targets {
                window.smooth_scroll.cancel(target);
            }
            return Ok(());
        }
        let mut remaining = step;
        let mut snapped_any = false;
        let mut changes: Vec<(Option<NodeId>, ScrollOffset)> = Vec::new();
        for target in chain {
            if remaining == 0 {
                break;
            }
            let Some(container) = scene.scroll_container(target).copied() else {
                continue;
            };
            if !container.accepts_horizontal() {
                continue;
            }
            let max = container.max_offset().x();
            if max == 0 {
                continue;
            }
            let current = current_container_offset(window, target, &container);
            let raw_x = (current.x() + remaining).clamp(0, max);
            if raw_x == current.x() {
                continue;
            }
            let raw_offset = ScrollOffset::new(raw_x, current.y());
            let dest =
                scene.snap_offset_for(target, current, raw_offset, SnapScrollKind::Directional);
            if dest != current {
                if dest != raw_offset {
                    remaining = 0;
                    snapped_any = true;
                } else {
                    remaining -= raw_x - current.x();
                }
                changes.push((target, dest));
            }
        }
        let fully_applied = remaining == 0;
        for target in cancel_targets {
            window.smooth_scroll.cancel(target);
        }
        for (target, offset) in changes {
            Self::apply_container_offset(window, target, offset, false);
        }
        if !fully_applied || snapped_any {
            window.wheel.reset();
        }
        Ok(())
    }

    /// PageUp/PageDown/Home/End 的滚动步；目标是焦点元素最近的可滚动祖先。
    ///
    /// 没有焦点或祖先链上没有可滚动容器时使用窗口根；overlay 内的焦点只
    /// 滚动层内容器。键盘滚动重置滚轮 residue。
    pub(super) fn scroll_by_key(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
    ) -> Result<(), HostError> {
        self.refresh_input_scene(window)?;
        let focused = self
            .runtime
            .presentation_of(window.ctx)
            .ok()
            .and_then(|snapshot| snapshot.focus());
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let chain = match focused {
            Some(node) => scene.scroll_chain_for_node(node),
            None => vec![None],
        };
        let found = chain.iter().find_map(|target| {
            let container = scene.scroll_container(*target).copied()?;
            (container.accepts_vertical() && container.scrollable_y())
                .then_some((*target, container))
        });
        let Some((target, container)) = found else {
            return Ok(());
        };
        let max = container.max_offset().y();
        let page = page_for(container.padding_box().height);
        let current = current_container_offset(window, target, &container);
        let base = window
            .smooth_scroll
            .target_offset(target)
            .unwrap_or(current);
        let (next, kind) = match key {
            VK_PRIOR => (base.y().saturating_sub(page), SnapScrollKind::Directional),
            VK_NEXT => (base.y().saturating_add(page), SnapScrollKind::Directional),
            VK_HOME => (0, SnapScrollKind::Endpoint),
            VK_END => (max, SnapScrollKind::Endpoint),
            _ => return Ok(()),
        };
        let wanted = ScrollOffset::new(base.x(), next.clamp(0, max));
        let dest = scene.snap_offset_for(target, base, wanted, kind);
        let reduced_motion = self.system_preferences.reduced_motion();
        Self::apply_scroll_target_with(
            window,
            target,
            container,
            current,
            dest,
            true,
            true,
            reduced_motion,
        );
        Ok(())
    }

    /// UIA 滚动动作的 UI 线程落点：只改目标容器的呈现偏移，不刷新 runtime。
    ///
    /// provider 已按发布树过滤；这里按当前场景重验目标容器、轴向与最大偏移，
    /// 并在两端夹取。被拒绝的动作不读取运行时快照，也不触发 reveal。
    pub(super) fn apply_accessibility_scroll(
        &mut self,
        window: &mut WindowHost,
        target: Option<NodeId>,
        command: ScrollCommand,
    ) {
        if !self.window_accepts_host_input(window) {
            return;
        }
        // 模态作用域锁住窗口级滚动；失效窗口按不可滚动处理。
        if self.runtime.has_modal_scope_in(window.ctx).unwrap_or(true) {
            return;
        }
        let Some(scene) = window.scene.as_ref() else {
            return;
        };
        let Some(container) = scene.scroll_container(target).copied() else {
            return;
        };
        let mut offset = current_container_offset(window, target, &container);
        match command {
            ScrollCommand::Steps {
                horizontal,
                vertical,
            } => {
                if let Some(step) = vertical {
                    if !container.accepts_vertical() || !container.scrollable_y() {
                        return;
                    }
                    let page = page_for(container.padding_box().height);
                    let line = window.wheel.line_step(page);
                    let delta = step_delta(step, page, line);
                    offset = with_axis_offset(
                        offset,
                        ScrollAxis::Vertical,
                        (offset.y() + delta).clamp(0, container.max_offset().y()),
                    );
                }
                if let Some(step) = horizontal {
                    if !container.accepts_horizontal() || !container.scrollable_x() {
                        return;
                    }
                    let page = page_for(container.padding_box().width);
                    let line = window.wheel.line_step(page);
                    let delta = step_delta(step, page, line);
                    offset = with_axis_offset(
                        offset,
                        ScrollAxis::Horizontal,
                        (offset.x() + delta).clamp(0, container.max_offset().x()),
                    );
                }
            }
            ScrollCommand::Percent {
                horizontal,
                vertical,
            } => {
                if let Some(percent) = vertical {
                    if !container.accepts_vertical() || !container.scrollable_y() {
                        return;
                    }
                    let Some(value) = percent_offset(percent, container.max_offset().y()) else {
                        return;
                    };
                    offset = with_axis_offset(offset, ScrollAxis::Vertical, value);
                }
                if let Some(percent) = horizontal {
                    if !container.accepts_horizontal() || !container.scrollable_x() {
                        return;
                    }
                    let Some(value) = percent_offset(percent, container.max_offset().x()) else {
                        return;
                    };
                    offset = with_axis_offset(offset, ScrollAxis::Horizontal, value);
                }
            }
        }
        let current = current_container_offset(window, target, &container);
        let kind = match command {
            ScrollCommand::Steps { .. } => SnapScrollKind::Directional,
            ScrollCommand::Percent { .. } => SnapScrollKind::Endpoint,
        };
        let dest = scene.snap_offset_for(target, current, offset, kind);
        window.smooth_scroll.cancel(target);
        if dest != current {
            self.scroll_container_to(window, target, dest);
        }
    }

    /// UIA ScrollItem：把元素逐层滚进最近的可滚动祖先。
    ///
    /// 模态作用域打开时以 topmost 根为显露上界；背景目标是 inert，不滚动
    /// 页面容器。目标已卸载时场景返回空变化，静默丢弃。
    pub(super) fn scroll_item_into_view(&mut self, window: &mut WindowHost, node: NodeId) {
        if !self.window_accepts_host_input(window) {
            return;
        }
        let boundary = self
            .runtime
            .topmost_modal_root_in(window.ctx)
            .ok()
            .flatten();
        let changes = match window.scene.as_ref() {
            Some(scene) => scene.scroll_offsets_to_reveal_within(node, boundary),
            None => return,
        };
        let scene = window.scene.take();
        if let Some(scene) = scene {
            self.apply_reveal_offsets(window, &scene, changes, false);
            window.scene = Some(scene);
        }
    }

    /// 应用显露计算出的偏移变化；有即时变化时返回 `true`，平滑启动时排入重绘并返回 `false`。
    ///
    /// 偏移已由场景按当前几何逐容器夹取。窗口根目标直接写宿主偏移，因为
    /// 它已经按最新场景夹取，旧场景的最大偏移不再参与判断；元素容器写入
    /// 每容器映射并推进环境代际，让下一次构建的缓存键跟随平移。
    pub(super) fn apply_reveal_offsets(
        &mut self,
        window: &mut WindowHost,
        scene: &Scene,
        changes: Vec<(Option<NodeId>, ScrollOffset)>,
        allow_smooth: bool,
    ) -> bool {
        let reduced_motion = self.system_preferences.reduced_motion();
        let mut changed_immediate = false;
        let mut started_smooth = false;
        for (target, offset) in changes {
            let current = match target {
                None => ScrollOffset::new(0, window.scroll_offset),
                Some(node) => window
                    .container_offsets
                    .get(&node)
                    .copied()
                    .unwrap_or(ScrollOffset::ZERO),
            };
            let smooth = allow_smooth
                && !reduced_motion
                && scene
                    .scroll_container(target)
                    .is_some_and(|c| c.scroll_behavior() == ScrollBehaviorVal::Smooth);
            if smooth {
                if let Some(immediate) = window.smooth_scroll.start(target, current, offset, false)
                {
                    if immediate != current {
                        write_reveal_offset(window, target, immediate);
                        changed_immediate = true;
                    }
                } else {
                    // `apply_reveal_offsets` 紧随 `build_scene` 之后运行，在此锚定此刻时钟避免首帧 tick 读到 0 增量。
                    if !window.is_motion_scheduled() {
                        window.motion_clock = Some(Instant::now());
                    }
                    started_smooth = true;
                }
                continue;
            }
            window.smooth_scroll.cancel(target);
            if current != offset {
                write_reveal_offset(window, target, offset);
                changed_immediate = true;
            }
        }
        if changed_immediate || started_smooth {
            // 显露不是滚轮输入：它改变偏移或启动平滑滚动时丢弃尚未应用的滚轮距离，
            // 与键盘滚动和内容重新夹取遵循同一条规则，同时在本次滚动重建保留按压目标。
            window.wheel.reset();
            window.reveal_requested = false;
            window.reveal_node = None;
            window.preserve_press_on_next_rebuild = true;
            window.paint_requested = true;
        }
        changed_immediate
    }
}

fn write_reveal_offset(window: &mut WindowHost, target: Option<NodeId>, offset: ScrollOffset) {
    match target {
        None => set_scroll_offset(window, offset.y()),
        Some(node) => {
            window.container_offsets.insert(node, offset);
            bump_env_generation(window);
            queue_scroll_event(window, node, true, true);
        }
    }
}

/// 将平滑滚动状态机本帧推进产出的 `(容器, 偏移)` 写回宿主窗口状态并推进环境代际。
pub(super) fn apply_smooth_scroll_updates(
    window: &mut WindowHost,
    updates: Vec<(Option<NodeId>, ScrollOffset)>,
) {
    let mut changed = false;
    for (target, offset) in updates {
        match target {
            None => {
                if window.scroll_offset != offset.y() {
                    set_scroll_offset(window, offset.y());
                    changed = true;
                }
            }
            Some(node) => {
                let current = window
                    .container_offsets
                    .get(&node)
                    .copied()
                    .unwrap_or(ScrollOffset::ZERO);
                let moved = current != offset;
                if moved {
                    window.container_offsets.insert(node, offset);
                    bump_env_generation(window);
                    changed = true;
                }
                let finished = window.smooth_scroll.target_offset(Some(node)).is_none();
                if moved || finished {
                    queue_scroll_event(window, node, moved, finished);
                }
            }
        }
    }
    if changed {
        window.preserve_press_on_next_rebuild = true;
    }
}

/// 待在 `commit_scene` 后派发的单容器滚动事件。
#[derive(Clone, Copy, Debug)]
pub(super) struct PendingScrollEvent {
    pub(super) node: NodeId,
    pub(super) emit_scroll: bool,
    pub(super) emit_scrollend: bool,
}

/// 按节点合并排队一条元素滚动事件。
pub(super) fn queue_scroll_event(
    window: &mut WindowHost,
    node: NodeId,
    emit_scroll: bool,
    emit_scrollend: bool,
) {
    if !emit_scroll && !emit_scrollend {
        return;
    }
    if let Some(existing) = window
        .pending_scroll_events
        .iter_mut()
        .find(|entry| entry.node == node)
    {
        existing.emit_scroll |= emit_scroll;
        existing.emit_scrollend |= emit_scrollend;
    } else {
        window.pending_scroll_events.push(PendingScrollEvent {
            node,
            emit_scroll,
            emit_scrollend,
        });
    }
}

/// 异常中断滚动条拖动：按独立 `&Runtime` 借用排入 `scrollend` 并补发被延后的无障碍树。
pub(super) fn abort_scrollbar_drag_with(
    runtime: &zenui_runtime::Runtime,
    window: &mut WindowHost,
) -> bool {
    let Some(drag) = window.scrollbar_drag.take() else {
        return false;
    };
    if drag.scrolled
        && let Some(node) = drag.target
    {
        queue_scroll_event(window, node, false, true);
    }
    crate::host::accessibility::flush_deferred_accessibility(runtime, window);
    true
}

/// 一次滚动条拖动：目标容器、轴、沿轴抓取偏移、是否产生过滚动、发起指针 ID 与最近一次同步的环境代际。
#[derive(Clone, Copy, Debug)]
pub(super) struct ScrollbarDrag {
    pub(super) target: Option<NodeId>,
    pub(super) axis: ScrollAxis,
    pub(super) grab: f32,
    pub(super) scrolled: bool,
    pub(super) pointer_id: u32,
    pub(super) drag_env_generation: u64,
}

/// 宿主当前保存的容器偏移；根只有垂直轴。
fn current_container_offset(
    window: &WindowHost,
    target: Option<NodeId>,
    container: &ScrollContainer,
) -> ScrollOffset {
    let stored = match target {
        None => ScrollOffset::new(0, window.scroll_offset),
        Some(node) => window
            .container_offsets
            .get(&node)
            .copied()
            .unwrap_or(ScrollOffset::ZERO),
    };
    container.clamp(stored)
}

fn axis_offset(offset: ScrollOffset, axis: ScrollAxis) -> i32 {
    match axis {
        ScrollAxis::Vertical => offset.y(),
        ScrollAxis::Horizontal => offset.x(),
    }
}

fn with_axis_offset(offset: ScrollOffset, axis: ScrollAxis, value: i32) -> ScrollOffset {
    match axis {
        ScrollAxis::Vertical => ScrollOffset::new(offset.x(), value),
        ScrollAxis::Horizontal => ScrollOffset::new(value, offset.y()),
    }
}

/// 一个 UIA 步长沿轴的逻辑像素增量。
pub(super) fn step_delta(step: ScrollStep, page: i32, line: i32) -> i32 {
    match step {
        ScrollStep::Line(true) => line,
        ScrollStep::Line(false) => -line,
        ScrollStep::Page(true) => page,
        ScrollStep::Page(false) => -page,
    }
}

/// 一个 notch 的滚轮单位。
pub(super) const WHEEL_NOTCH_UNITS: i64 = 120;

/// ADR-0010 的一行逻辑像素高度。
pub(super) const WHEEL_LINE_HEIGHT: i64 = 24;

/// 当前系统设置的滚轮行数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WheelLines {
    /// 系统设置关闭了滚轮滚动。
    Disabled,
    /// 一个 notch 滚动固定行数。
    Lines(u32),
    /// 一个 notch 滚动一页；页高在应用偏移时传入。
    Page,
}

impl WheelLines {
    /// 一个 notch 的逻辑像素；`page` 只由 `Page` 使用。
    pub(super) fn notch_pixels(self, page: i32) -> i64 {
        match self {
            Self::Disabled | Self::Lines(0) => 0,
            Self::Lines(lines) => i64::from(lines) * WHEEL_LINE_HEIGHT,
            Self::Page => i64::from(page.max(1)),
        }
    }
}

/// 一个 activation 的滚轮累积器与锚点。
///
/// 单位是 1/120 notch 的逻辑像素；正值表示向前滚动（内容向上）。
#[derive(Clone, Copy, Debug)]
pub(super) struct WheelScroll {
    pub(super) lines: WheelLines,
    pub(super) accumulator: i64,
    pub(super) anchor: i64,
}

impl WheelScroll {
    pub(super) fn from_system() -> Self {
        Self {
            lines: system_wheel_lines(),
            accumulator: 0,
            anchor: 0,
        }
    }

    pub(super) fn reset(&mut self) {
        self.accumulator = 0;
        self.anchor = 0;
    }

    /// 行数设置变化时丢弃未应用的 residue。
    pub(super) fn set_lines(&mut self, lines: WheelLines) {
        if lines != self.lines {
            self.lines = lines;
            self.reset();
        }
    }

    /// 返回本事件应移动的逻辑像素；正向 notch 使 offset 减小。
    ///
    /// `page` 是 `WheelLines::Page` 使用的逻辑页高。
    pub(super) fn step(&mut self, delta: i32, page: i32) -> i32 {
        if matches!(self.lines, WheelLines::Disabled | WheelLines::Lines(0)) {
            self.reset();
            return 0;
        }
        let notch = self.lines.notch_pixels(page);
        self.accumulator = self
            .accumulator
            .saturating_add(i64::from(delta).saturating_mul(notch));
        let pixels = self.accumulator / WHEEL_NOTCH_UNITS;
        let step = pixels.saturating_sub(self.anchor);
        self.anchor = pixels;
        step.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    }

    /// UIA 小步长的行像素；与一个滚轮 notch 使用同一系统设置。
    pub(super) fn line_step(&self, page: i32) -> i32 {
        i32::try_from(self.lines.notch_pixels(page)).unwrap_or(i32::MAX)
    }
}

/// ADR-0010 的翻页步长：保留 24 逻辑像素重叠，至少 1 像素。
pub(super) fn page_step(scene: Option<&Scene>) -> i32 {
    scene.map_or(1, |scene| page_for(scene.viewport().height()))
}

/// 一个容器视口范围的翻页步长；保留 24 逻辑像素重叠，至少 1 像素。
pub(super) fn page_for(extent: f32) -> i32 {
    ((extent - 24.0).floor() as i32).max(1)
}

/// 0..=100 映射到 `[0, max]`，按最近整数逻辑像素四舍五入，半值远离零。
/// 非有限或越界百分比返回 `None`。
pub(super) fn percent_offset(percent: f64, max: i32) -> Option<i32> {
    if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
        return None;
    }
    Some((f64::from(max) * (percent / 100.0)).round() as i32)
}

/// thumb 拖动落点：指针位置与抓取偏移换算为 `[0, max]` 内的滚动偏移。
///
/// 没有行程（thumb 填满轨道）或内容不可滚动时返回 `None`，拖动保持原偏移。
pub(super) fn scrollbar_drag_offset(
    track: Rect,
    thumb: Rect,
    grab: f32,
    pointer: f32,
    max: i32,
    axis: ScrollAxis,
) -> Option<i32> {
    let (start, travel) = match axis {
        ScrollAxis::Vertical => (track.y, track.height - thumb.height),
        ScrollAxis::Horizontal => (track.x, track.width - thumb.width),
    };
    if travel <= 0.0 || max <= 0 {
        return None;
    }
    let fraction = ((pointer - grab - start) / travel).clamp(0.0, 1.0);
    Some((fraction * max as f32).round() as i32)
}

/// 采用场景夹取后的偏移；被夹取时丢弃滚轮 residue。
pub(super) fn adopt_scroll_offset(window: &mut WindowHost, scene: &Scene, requested: i32) {
    let applied = scene.scroll_offset();
    if applied != requested {
        set_scroll_offset(window, applied);
        window.wheel.reset();
    }
}

/// 采用场景夹取后的每容器偏移，并丢弃已不在场景中的容器条目。
///
/// 场景已经按夹取后的值构建；这里只同步宿主保存值，供下一次输入从实际
/// 偏移继续。值变化推进环境代际，保证下一次场景构建的缓存键也前进。
pub(super) fn adopt_container_offsets(window: &mut WindowHost, scene: &Scene) {
    let mut changed = false;
    let live: Vec<(NodeId, ScrollOffset)> = scene
        .scroll_containers()
        .iter()
        .filter_map(|container| container.node().map(|node| (node, container.offset())))
        .collect();
    let before = window.container_offsets.len();
    window
        .container_offsets
        .retain(|node, _| live.iter().any(|(candidate, _)| candidate == node));
    if window.container_offsets.len() != before {
        changed = true;
    }
    for (node, offset) in live {
        match window.container_offsets.get_mut(&node) {
            Some(previous) => {
                if *previous != offset {
                    *previous = offset;
                    changed = true;
                }
            }
            None => {
                if offset != ScrollOffset::ZERO {
                    window.container_offsets.insert(node, offset);
                    changed = true;
                }
            }
        }
    }
    if changed {
        bump_env_generation(window);
    }
}

/// 更新已应用的滚动偏移；变化推进环境代际，让场景键跟随平移。
///
/// 显式滚动在输入处理时就按当前内容范围夹取，因此场景构建拿到的是最终
/// 偏移与已推进的代际；这里的夹取分支只处理内容范围本身变化后的修正。
pub(super) fn set_scroll_offset(window: &mut WindowHost, offset: i32) {
    if window.scroll_offset != offset {
        window.scroll_offset = offset;
        window.defer_row_window_sync = false;
        bump_env_generation(window);
    }
}

/// `content_y` 在行带里所属的行；行带外或退化行高返回 `None`。
pub(super) fn row_containing(band: SceneRowBand, content_y: f32) -> Option<usize> {
    let row_height = band.row_height();
    if !row_height.is_finite() || row_height <= 0.0 {
        return None;
    }
    let row = (content_y - band.top()) / row_height;
    (row >= 0.0 && row < band.total_rows() as f32).then_some(row.floor() as usize)
}

/// 第一遍场景之后、在场景构建调用栈之外应用的行窗口集合。
///
/// pending 是**按 band 的集合**而不是单个 `Option<RowWindow>`：同一屏可以
/// 有多个窗口化 `For`，其中还可以有嵌套行带。
#[derive(Default)]
pub(super) struct PendingRowWindows {
    pub(super) bands: Vec<(u64, RowWindow)>,
}

impl PendingRowWindows {
    pub(super) fn is_empty(&self) -> bool {
        self.bands.is_empty()
    }
}

/// 从第一遍场景的行带几何计算每个窗口化 `For` 的目标挂载窗口。
///
/// 纯计算：不触碰 runtime，也不运行任何用户 factory。目标与当前请求相同
/// 时由 `set_row_windows` 的快速路径吸收，不会触发刷新。
pub(super) fn pending_row_windows(scene: &Scene) -> PendingRowWindows {
    let bands = scene
        .row_bands()
        .iter()
        .filter_map(|band| {
            scene
                .row_window_for(*band)
                .map(|(first, count)| (band.key(), RowWindow::new(first, count)))
        })
        .collect();
    PendingRowWindows { bands }
}

/// WM_MOUSEWHEEL/WM_MOUSEHWHEEL 的屏幕坐标换算成窗口逻辑坐标。
fn wheel_point(window: &WindowHost, lparam: LPARAM) -> Point {
    let mut point = POINT {
        x: (lparam.0 & 0xffff) as u16 as i16 as i32,
        y: ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32,
    };
    // 安全：point 是本地输入输出缓冲；hwnd 由窗口条目持有。
    unsafe {
        let _ = ScreenToClient(window.hwnd(), &mut point);
    }
    let scale = window
        .scene
        .as_ref()
        .map_or(1.0, |scene| scene.viewport().scale());
    Point::new(point.x as f32 / scale, point.y as f32 / scale)
}
