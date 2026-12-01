//! 滚轮、滚动条与行窗口。
//!
//! 负责滚轮累积与取整、滚动条 thumb 拖动与轨道翻页、键盘翻页与显露，
//! 以及行带几何到窗口化 `For` 挂载窗口的换算。滚动只改宿主偏移并推进窗口
//! 环境代际，不提交运行时快照。

use super::*;

use crate::host::accessibility::ScrollCommand;
use crate::host::gpu::PendingScene;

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
    ) -> Result<Scene, HostError> {
        let PendingScene {
            mut scene,
            row_windows,
        } = pending;
        if row_windows.is_empty() {
            return Ok(scene);
        }
        let focus_leaves = {
            let offset = scene.scroll_offset() as f32;
            snapshot.focus().is_some_and(|focused| {
                let Some(element) = scene.node(focused) else {
                    return false;
                };
                let content_y = element.rect().y + offset;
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
                let (width, height) = client_size(window.hwnd())?;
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
                        return self.recover_row_window_failure(window, snapshot, scene, error);
                    }
                }
            }
            // 运行时已经回滚请求；行工厂拒绝新窗口不是致命会话错误。
            Err(error @ (WindowError::WrongRuntime | WindowError::DuplicateRowBand)) => {
                return Err(HostError::WindowState(error));
            }
            Err(error) => {
                return self.recover_row_window_failure(window, snapshot, scene, error);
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
        let (width, height) = client_size(window.hwnd())?;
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
        let (width, height) = client_size(window.hwnd())?;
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
    ) -> Result<(), HostError> {
        // 上一次拖动只会在捕获丢失后留下；按下总是重新开始一次手势。
        window.scrollbar_drag = None;
        let thumb = bar.thumb();
        if thumb.contains(point) {
            // 捕获指针：拖动离开轨道后松开仍回到本窗口。
            // 安全：捕获转移会同步向旧捕获窗口送出 WM_CAPTURECHANGED；
            // 在禁止重入的窗口里调用 SetCapture。
            self.without_routing(Some(window.hwnd()), |_| unsafe {
                SetCapture(window.hwnd());
            });
            window.scrollbar_drag = Some(point.y - thumb.y);
            return Ok(());
        }
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            return Ok(());
        }
        let step = page_step(Some(scene));
        let target = if point.y < thumb.y {
            window.scroll_offset.saturating_sub(step)
        } else {
            window.scroll_offset.saturating_add(step)
        }
        .clamp(0, max);
        self.explicit_scroll(window, target);
        Ok(())
    }

    /// thumb 拖动：按指针位置换算夹取后的偏移，不重新评估元素按压。
    pub(super) fn drag_scrollbar(
        &mut self,
        window: &mut WindowHost,
        point: Point,
    ) -> Result<(), HostError> {
        let Some(grab) = window.scrollbar_drag else {
            return Ok(());
        };
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let Some(bar) = scene.scrollbar() else {
            self.end_scrollbar_drag(window);
            return Ok(());
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            self.end_scrollbar_drag(window);
            return Ok(());
        }
        let Some(offset) = scrollbar_drag_offset(bar.track(), bar.thumb(), grab, point.y, max)
        else {
            return Ok(());
        };
        window.hovered = None;
        if window.scroll_offset != offset {
            self.explicit_scroll(window, offset);
        }
        Ok(())
    }

    /// 结束 thumb 拖动并安排释放捕获；没有拖动时是空操作。
    pub(super) fn end_scrollbar_drag(&mut self, window: &mut WindowHost) -> bool {
        if window.scrollbar_drag.take().is_none() {
            return false;
        }
        window.release_capture = true;
        window.paint_requested = true;
        true
    }

    /// 接收组件能力的滚动请求：最后一个目标成为下一次场景构建的显露目标。
    ///
    /// 目标必须属于该窗口；请求由运行时按树保存，取走即清空。宿主只记录
    /// 意图，偏移仍在场景构建时按当前几何计算。
    pub(super) fn accept_scroll_requests(&mut self, key: &'static str) {
        let Some(ctx) = self.windows.get(key).map(|window| window.ctx) else {
            return;
        };
        let Ok(requests) = self.runtime.take_scroll_requests_of(ctx) else {
            return;
        };
        let Some(target) = requests.last().map(|request| request.target()) else {
            return;
        };
        let Some(window) = self.windows.get_mut(key) else {
            return;
        };
        window.reveal_node = Some(target);
        // 显式请求优先于自动焦点显露：只做一次显露，不叠加两次滚动。
        window.reveal_requested = false;
        window.paint_requested = true;
    }

    /// 显式滚动落点：丢弃待决显露与滚轮 residue，保留 capture-based 按压目标。
    pub(super) fn explicit_scroll(&mut self, window: &mut WindowHost, offset: i32) {
        let max = window.scene.as_ref().map_or(0, Scene::max_scroll_offset);
        window.reveal_requested = false;
        window.reveal_node = None;
        window.wheel.reset();
        set_scroll_offset(window, offset.clamp(0, max));
        window.preserve_press_on_next_rebuild = true;
        window.paint_requested = true;
    }

    /// 一次滚轮事件：先把 typed wheel 路由给指针下的元素，未被消费时再按
    /// ADR-0010 累积、取整、夹取；正向 notch 减小 offset。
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
            self.apply_wheel_delta(window, delta)?;
        }
        Ok(())
    }

    /// 水平滚轮：只有 typed 事件，没有原生水平滚动默认。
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
        self.dispatch_wheel_event(
            window,
            WheelDelta::new(f32::from(delta) / 120.0, 0.0),
            point,
        )?;
        Ok(())
    }

    /// 宿主滚轮默认动作：按 ADR-0010 累积、取整、夹取；正向 notch 减小 offset。
    pub(super) fn apply_wheel_delta(
        &mut self,
        window: &mut WindowHost,
        delta: i16,
    ) -> Result<(), HostError> {
        let page = page_step(window.scene.as_ref());
        let step = window.wheel.step(i32::from(delta), page);
        if step == 0 {
            return Ok(());
        }
        // 与内容范围对齐后再记录偏移；越界部分丢弃滚轮 residue，避免下一次
        // 反向滚动先补掉未应用的距离。
        let max = window.scene.as_ref().map_or(0, Scene::max_scroll_offset);
        let requested = window.scroll_offset.saturating_sub(step);
        let target = requested.clamp(0, max);
        if target != requested {
            window.wheel.reset();
        }
        // 显式滚动优先：丢弃尚未应用的显露请求。
        window.reveal_requested = false;
        window.reveal_node = None;
        set_scroll_offset(window, target);
        window.preserve_press_on_next_rebuild = true;
        window.paint_requested = true;
        Ok(())
    }

    /// PageUp/PageDown/Home/End 的滚动步；键盘滚动重置滚轮 residue。
    pub(super) fn scroll_by_key(
        &mut self,
        window: &mut WindowHost,
        key: VIRTUAL_KEY,
    ) -> Result<(), HostError> {
        self.refresh_input_scene(window)?;
        let Some(scene) = window.scene.as_ref() else {
            return Ok(());
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            // ADR：最大偏移为零时不消费滚动键；这里不改变任何状态。
            return Ok(());
        }
        // 显式滚动优先：丢弃尚未应用的显露请求。
        let step = page_step(Some(scene));
        let target = match key {
            VK_PRIOR => window.scroll_offset.saturating_sub(step),
            VK_NEXT => window.scroll_offset.saturating_add(step),
            VK_HOME => 0,
            VK_END => max,
            _ => return Ok(()),
        };
        self.explicit_scroll(window, target);
        Ok(())
    }

    /// UIA 滚动动作的 UI 线程落点：只改宿主呈现偏移，不刷新 runtime。
    ///
    /// provider 已按发布树过滤；这里按当前场景重验窗口与最大偏移，并在两端
    /// 夹取。被拒绝的动作不读取运行时快照，也不触发 reveal。
    pub(super) fn apply_accessibility_scroll(
        &mut self,
        window: &mut WindowHost,
        command: ScrollCommand,
    ) {
        if !self.window_accepts_host_input(window) {
            return;
        }
        let Some(scene) = window.scene.as_ref() else {
            return;
        };
        let max = scene.max_scroll_offset();
        if max == 0 {
            return;
        }
        let page = page_step(Some(scene));
        let line = window.wheel.line_step(page);
        let Some(target) = scroll_target(window.scroll_offset, max, command, page, line) else {
            return;
        };
        self.explicit_scroll(window, target);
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

/// 聚焦元素的显露目标：优先 caret 几何，否则用元素边框。
///
/// 返回新的偏移；`None` 表示不需要移动。几何已经是场景坐标（已按当前偏移
/// 平移）。
pub(super) fn reveal_target(scene: &Scene, focused: NodeId) -> Option<i32> {
    scene.reveal_offset_for(focused)
}

/// ADR-0010 的翻页步长：保留 24 逻辑像素重叠，至少 1 像素。
pub(super) fn page_step(scene: Option<&Scene>) -> i32 {
    scene.map_or(1, |scene| {
        ((scene.viewport().height() - 24.0).floor() as i32).max(1)
    })
}

/// 一次 UIA 滚动请求的夹取落点；返回 `None` 表示无需改变偏移。
pub(super) fn scroll_target(
    current: i32,
    max: i32,
    request: ScrollCommand,
    page: i32,
    line: i32,
) -> Option<i32> {
    let target = match request {
        ScrollCommand::PageUp => current.saturating_sub(page),
        ScrollCommand::PageDown => current.saturating_add(page),
        ScrollCommand::LineUp => current.saturating_sub(line),
        ScrollCommand::LineDown => current.saturating_add(line),
        ScrollCommand::Percent(percent) => {
            if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
                return None;
            }
            percent_offset(percent, max)
        }
    };
    let target = target.clamp(0, max);
    (target != current).then_some(target)
}

/// 0..=100 映射到 `[0, max]`，按最近整数逻辑像素四舍五入，半值远离零。
pub(super) fn percent_offset(percent: f64, max: i32) -> i32 {
    (f64::from(max) * (percent / 100.0)).round() as i32
}

/// thumb 拖动落点：指针位置与抓取偏移换算为 `[0, max]` 内的滚动偏移。
///
/// 没有行程（thumb 填满轨道）或内容不可滚动时返回 `None`，拖动保持原偏移。
pub(super) fn scrollbar_drag_offset(
    track: Rect,
    thumb: Rect,
    grab: f32,
    pointer_y: f32,
    max: i32,
) -> Option<i32> {
    let travel = track.height - thumb.height;
    if travel <= 0.0 || max <= 0 {
        return None;
    }
    let fraction = ((pointer_y - grab - track.y) / travel).clamp(0.0, 1.0);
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
