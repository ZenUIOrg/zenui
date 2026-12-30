//! 覆盖层滚动条 thumb 拖动、轨道翻页与拖动生命周期收口。
//!
//! 覆盖层滚动条与滚轮、键盘及 UIA 共享同一份宿主每容器偏移；thumb 拖动期间
//! 跳过只因自身偏移推进导致的输入前场景重建，并在结束、取消、失捕、失焦、
//! 菜单或窗口禁用时统一收口 `scrollend` 与延后的 UIA 发布。

use super::*;

impl Host {
    /// 滚动条按下：thumb 开始拖动并捕获指针，轨道点击向指针一侧翻一页。
    pub(in crate::host) fn scrollbar_pressed(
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
            window.release_capture = false;
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
            let grab = match active_bar.axis() {
                ScrollAxis::Vertical => active_point.y - thumb.y,
                ScrollAxis::Horizontal => active_point.x - thumb.x,
            };
            let drag_env_generation = window
                .scene
                .as_ref()
                .map_or(window.env_generation, |s| s.cache_key().env_generation());
            let pointer_type = window
                .hover_pointer
                .filter(|hover| hover.id == pointer_id)
                .map_or(zenui_runtime::PointerType::Mouse, |hover| {
                    hover.pointer_type
                });
            window.active_pointer = Some(ActivePointer {
                id: pointer_id,
                pointer_type,
                routed_to_runtime: false,
            });
            window.scrollbar_drag = Some(ScrollbarDrag {
                target: bar.container(),
                axis: bar.axis(),
                grab,
                scrolled: false,
                pointer_id,
                drag_env_generation,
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
    pub(in crate::host) fn drag_scrollbar(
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
            let prev_env = window.env_generation;
            self.scroll_container_to(window, drag.target, next);
            if let Some(active_drag) = window.scrollbar_drag.as_mut()
                && active_drag.drag_env_generation == prev_env
            {
                active_drag.drag_env_generation = window.env_generation;
            }
        }
        Ok(())
    }

    /// 结束 thumb 拖动并安排释放捕获；若容器启用了 `scroll-snap-type`，在松手时就近吸附。
    pub(in crate::host) fn end_scrollbar_drag(&mut self, window: &mut WindowHost) -> bool {
        let Some(drag) = window.scrollbar_drag.take() else {
            return false;
        };
        if window
            .active_pointer
            .is_some_and(|active| active.id == drag.pointer_id && !active.routed_to_runtime)
        {
            window.active_pointer = None;
        }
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

    /// 异常中断 thumb 拖动（取消、失焦、捕获丢失、进入菜单或禁用）：排入 `scrollend` 并补发无障碍树。
    pub(in crate::host) fn abort_scrollbar_drag(&self, window: &mut WindowHost) -> bool {
        abort_scrollbar_drag_with(&self.runtime, window)
    }
}

/// 异常中断滚动条拖动：仅在窗口仍存活且可见时排入 `scrollend` 并补发被延后的无障碍树。
pub(in crate::host) fn abort_scrollbar_drag_with(
    runtime: &zenui_runtime::Runtime,
    window: &mut WindowHost,
) -> bool {
    let Some(drag) = window.scrollbar_drag.take() else {
        return false;
    };
    if window
        .active_pointer
        .is_some_and(|active| active.id == drag.pointer_id && !active.routed_to_runtime)
    {
        window.active_pointer = None;
    }
    if !window.close_requested && runtime.window_visible(window.ctx) {
        if drag.scrolled
            && let Some(node) = drag.target
        {
            queue_scroll_event(window, node, false, true);
        }
        crate::host::accessibility::flush_deferred_accessibility(runtime, window);
    }
    true
}

/// 一次滚动条拖动：目标容器、轴、沿轴抓取偏移、是否产生过滚动、发起指针 ID 与最近一次同步的环境代际。
#[derive(Clone, Copy, Debug)]
pub(in crate::host) struct ScrollbarDrag {
    pub(in crate::host) target: Option<NodeId>,
    pub(in crate::host) axis: ScrollAxis,
    pub(in crate::host) grab: f32,
    pub(in crate::host) scrolled: bool,
    pub(in crate::host) pointer_id: u32,
    pub(in crate::host) drag_env_generation: u64,
}

/// thumb 拖动落点：指针位置与抓取偏移换算为 `[0, max]` 内的滚动偏移。
///
/// 没有行程（thumb 填满轨道）或内容不可滚动时返回 `None`，拖动保持原偏移。
pub(in crate::host) fn scrollbar_drag_offset(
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
