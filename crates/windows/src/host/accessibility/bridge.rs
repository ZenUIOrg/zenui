//! 宿主侧的 UIA 集成：派生树发布、provider 交付与动作队列执行。
//!
//! 每次提交场景都用同一份快照整体替换发布树（ADR-0012）；provider 线程
//! 只把写动作入队并唤醒 UI 线程，UI 线程在每条动作之后重新验证当前树与
//! 窗口状态，并结算动作产生的窗口请求。COM provider 实现与树类型在父
//! 模块。

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use zenui_render::accessibility::range_value_of;
use zenui_runtime::ChangeSubject;

use super::*;

use crate::host::accessibility;
use crate::host::host_message;
use crate::host::input::ignore_expected_dispatch;
use crate::host::{Host, HostError, WindowHost};

/// 唤醒窗口的 UI 线程以执行排队的辅助技术动作。
///
/// provider 线程只入队；投递失败时入队方撤回动作并向 UIA 报告不可用。
pub(crate) fn post_uia_action(hwnd: HWND) -> bool {
    // 安全：HWND 由窗口条目持有；消息只排队，不跨线程解引用。
    unsafe { PostMessageW(Some(hwnd), host_message::UIA_ACTION, WPARAM(0), LPARAM(0)).is_ok() }
}

fn publish_accessibility_for(window: &WindowHost, snapshot: &PresentationSnapshot, scene: &Scene) {
    let generation = scene.a11y_generation();
    let build_id = scene.build_id();
    let unchanged = window.accessibility.tree().is_some()
        && window.a11y_published_meta.borrow().as_ref().is_some_and(
            |(prev_build_id, prev_gen, enabled, title)| {
                let geom_same = if generation != 0 {
                    *prev_gen == generation
                        && window.accessibility.published_generation() == Some(generation)
                } else {
                    *prev_build_id == build_id
                };
                geom_same && *enabled == window.enabled && title == &window.title
            },
        );
    if unchanged {
        return;
    }
    let mut ids = window.accessibility_ids.borrow_mut();
    let tree = accessibility::build_tree(snapshot, scene, &window.title, window.enabled, &mut ids);
    drop(ids);
    window
        .accessibility
        .publish_with_generation(tree, snapshot.revision(), generation);
    *window.a11y_published_meta.borrow_mut() =
        Some((build_id, generation, window.enabled, window.title.clone()));
}

/// 退出 `WM_EXITSIZEMOVE` 模态缩放或滚动条拖动后补发被延后的无障碍树发布。
pub(in crate::host) fn flush_deferred_accessibility(
    runtime: &zenui_runtime::Runtime,
    window: &WindowHost,
) {
    if window.a11y_suppressed
        || window.close_requested
        || window.in_size_move
        || window.scrollbar_drag.is_some()
        || !runtime.window_visible(window.ctx)
        || !(window.uia_active || crate::host::uia_clients_listening())
    {
        return;
    }
    if let (Some(snapshot), Some(scene)) =
        (window.committed_snapshot.as_ref(), window.scene.as_ref())
        && snapshot.revision() == scene.cache_key().snapshot_revision()
    {
        publish_accessibility_for(window, snapshot, scene);
    }
}

/// 提交场景并在无障碍已激活时更新窗口的可访问性树。
///
/// 树与场景来自同一份快照，因此名称、状态和边界始终对应屏幕上这一帧。
/// 当无 UIA 客户端监听且窗口尚未收到 `WM_GETOBJECT` 时，提交路径完全跳过
/// 无障碍树构建与 COM 事件投递，收到 `WM_GETOBJECT` 或诊断读取时再按需派生；
/// 窗口处于模态缩放（`WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE`）或活动滚动条 thumb 拖动期间延后至结束时发布。
pub(in crate::host) fn commit_scene(
    host: &mut Host,
    window: &mut WindowHost,
    snapshot: &PresentationSnapshot,
    scene: Scene,
) -> bool {
    // 隐藏或已请求关闭的窗口不发布可访问性树。守卫放在所有提交路径共用的
    // 这里，缓存重绘等路径不会在清除之后重新发布。
    if window.close_requested || !host.runtime.window_visible(window.ctx) {
        window.accessibility.clear();
        *window.a11y_published_meta.borrow_mut() = None;
    } else {
        window.a11y_suppressed = false;
        if !window.in_size_move
            && window.scrollbar_drag.is_none()
            && (window.uia_active || crate::host::uia_clients_listening())
        {
            publish_accessibility_for(window, snapshot, &scene);
        }
    }
    window.committed_snapshot = Some(snapshot.clone());
    window.scene = Some(scene);
    // 仅在场景真正提交到 `window.scene` 后才推进拖动同步代际，位于事实/滚动回调之前：
    // 未提交的遮挡/超时候选构建不会污染快路径，回调产生的外部 env 变化仍会触发刷新。
    if let Some(drag) = window.scrollbar_drag.as_mut() {
        drag.drag_env_generation = window.env_generation;
    }
    // 场景是光标语义的唯一来源；提交后就地刷新，禁用、命中路径或角色变化
    // 不需要等到下一次鼠标移动。
    host.refresh_cursor(window);
    // 事实取样与元素几何回写发生在成功提交之后、State 借用之外；处理器提交的新状态只
    // 请求下一条宿主回合重绘，不从渲染路径递归重建。
    let geom_changed = sync_scene_geometries(host, window, snapshot.revision());
    let scroll_changed = dispatch_pending_scroll_events(host, window);
    let facts_changed = dispatch_anchor_facts(host, window);
    let motion_changed = dispatch_overlay_motion(host, window);
    geom_changed || scroll_changed || facts_changed || motion_changed
}

fn container_offsets_hash(
    offsets: &std::collections::BTreeMap<zenui_presentation::NodeId, zenui_render::ScrollOffset>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    struct Fnv1a(u64);
    impl Hasher for Fnv1a {
        fn finish(&self) -> u64 {
            self.0
        }
        fn write(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.0 ^= u64::from(b);
                self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    let mut hasher = Fnv1a(0xcbf2_9ce4_8422_2325);
    for (node, off) in offsets {
        node.hash(&mut hasher);
        off.x().hash(&mut hasher);
        off.y().hash(&mut hasher);
    }
    hasher.finish()
}

/// 将本帧场景中所有已布局元素的几何与滚动尺寸回写至 runtime，供 `ElementRef::rect`/`geometry`
/// 读取并在尺寸变化时触发 `on:resize`。
///
/// 若快照版本、视口、滚动偏移均未变且本帧未发生重排或动画，几何严格未变，直接零分配跳过。
fn sync_scene_geometries(host: &mut Host, window: &mut WindowHost, snapshot_rev: u64) -> bool {
    let Some(scene) = window.scene.as_ref() else {
        return false;
    };
    let stats = scene.layout_stats();
    let key = scene.cache_key();
    let geom_key = (
        snapshot_rev,
        key.env_generation(),
        key.interaction_generation(),
        scene.viewport(),
        scene.scroll_offset(),
        container_offsets_hash(&window.container_offsets),
    );
    // Tier-1A/1B/1C 增量发射已验证所有布局盒与滚动范围严格不变（仅纯绘制或叶变换变化）；
    // 命中该快路径时跳过 O(N) 元素扫描并保持 `last_geom_sync` 缓存不失效。
    let pure_visual_patch = scene.is_incremental_patch();
    if window.last_geom_sync == Some(geom_key)
        && stats.nodes_recomputed() == 0
        && stats.full_rebuilds() == 0
        && (!scene.is_animating() || pure_visual_patch)
    {
        return false;
    }
    // 非增量动画（可能触发布局或非 Tier-1C 滚动扩展变化）仍在推进时不缓存最终静止键，
    // 确保动画结束后的首帧静止态（`is_animating: true -> false`）仍能把最终几何回写至 runtime。
    window.last_geom_sync = if scene.is_animating() && !pure_visual_patch {
        None
    } else {
        Some(geom_key)
    };
    let geometries: Vec<(zenui_presentation::NodeId, zenui_runtime::ElementGeometry)> = scene
        .elements()
        .iter()
        .filter(|el| host.runtime.is_geometry_observed(el.id()))
        .map(|el| {
            let r = el.rect();
            let rect = zenui_runtime::Rect::new(r.x, r.y, r.width, r.height);
            let cr = el.css_content_rect();
            let content_rect = zenui_runtime::Rect::new(cr.x, cr.y, cr.width, cr.height);
            let geom = if let Some(sc) = scene.scroll_container(Some(el.id())) {
                let pb = sc.padding_box();
                zenui_runtime::ElementGeometry {
                    rect,
                    content_rect,
                    scroll_offset: (sc.offset().x() as f32, sc.offset().y() as f32),
                    scroll_size: (sc.content_width(), sc.content_height()),
                    client_size: (pb.width, pb.height),
                }
            } else {
                zenui_runtime::ElementGeometry {
                    rect,
                    content_rect,
                    scroll_offset: (0.0, 0.0),
                    scroll_size: (r.width, r.height),
                    client_size: (r.width, r.height),
                }
            };
            (el.id(), geom)
        })
        .collect();
    if geometries.is_empty() {
        return false;
    }
    let report = host.runtime.sync_element_geometries(geometries);
    host.surface_turn_report(Some(window.ctx.key()), &report);
    report.is_ok_and(|report| report.changed())
}

/// 派发本帧排队的元素滚动事件（`on:scroll` / `on:scrollend`），指标取自刚提交的场景。
fn dispatch_pending_scroll_events(host: &mut Host, window: &mut WindowHost) -> bool {
    let pending = std::mem::take(&mut window.pending_scroll_events);
    if pending.is_empty() {
        return false;
    }
    let metrics: Vec<_> = {
        let Some(scene) = window.scene.as_ref() else {
            return false;
        };
        pending
            .into_iter()
            .filter_map(|ev| {
                let sc = scene.scroll_container(Some(ev.node))?;
                let pb = sc.padding_box();
                Some((
                    ev,
                    sc.offset().x() as f32,
                    sc.offset().y() as f32,
                    sc.content_width(),
                    sc.content_height(),
                    pb.width,
                    pb.height,
                ))
            })
            .collect()
    };
    let mut changed = false;
    for (ev, sx, sy, sw, sh, cw, ch) in metrics {
        if ev.emit_scroll {
            let report = host
                .runtime
                .dispatch_scroll_node(ev.node, sx, sy, sw, sh, cw, ch, false);
            host.surface_turn_report(Some(window.ctx.key()), &report);
            changed |= report.is_ok_and(|report| report.changed());
        }
        if ev.emit_scrollend {
            let report = host
                .runtime
                .dispatch_scroll_node(ev.node, sx, sy, sw, sh, cw, ch, true);
            host.surface_turn_report(Some(window.ctx.key()), &report);
            changed |= report.is_ok_and(|report| report.changed());
        }
    }
    changed
}

/// 把场景本帧完成的 overlay 进入/退出读数交回 runtime。
fn dispatch_overlay_motion(host: &mut Host, window: &WindowHost) -> bool {
    let Some(scene) = window.scene.as_ref() else {
        return false;
    };
    let entered: Vec<_> = scene.entered_overlay_roots().to_vec();
    let exited: Vec<_> = scene.exited_overlay_roots().to_vec();
    if entered.is_empty() && exited.is_empty() {
        return false;
    }
    match host
        .runtime
        .dispatch_overlay_motion(Some(window.ctx), &entered, &exited)
    {
        Ok(report) => report.changed(),
        Err(zenui_runtime::WindowError::Stale) | Err(zenui_runtime::WindowError::WrongRuntime) => {
            false
        }
        Err(error) => {
            host.note_window_diagnostic(
                window.ctx.key(),
                format!("overlay motion fact dispatch failed: {error}"),
            );
            false
        }
    }
}

/// 把成功提交场景里的锚点读数交回 runtime；返回是否推进了已提交帧。
fn dispatch_anchor_facts(host: &mut Host, window: &mut WindowHost) -> bool {
    let key = window.ctx.key();
    let subscriptions = match host.runtime.anchor_fact_subscriptions(Some(window.ctx)) {
        Ok(subscriptions) => subscriptions,
        // 关闭中的窗口不再有事实目标；这是正常的竞态，不是宿主错误。
        Err(zenui_runtime::WindowError::Stale) | Err(zenui_runtime::WindowError::WrongRuntime) => {
            return false;
        }
        Err(error) => {
            host.note_window_diagnostic(key, format!("anchor fact query failed: {error}"));
            return false;
        }
    };
    if subscriptions.is_empty() {
        return false;
    }
    let Some(scene) = window.scene.as_ref() else {
        return false;
    };
    let sequence = scene.sequence();
    let facts: Vec<zenui_runtime::AnchorFact> = subscriptions
        .into_iter()
        .filter_map(|subscription| {
            let anchor = subscription.anchor()?;
            let visible = scene.anchor_visibility(anchor).is_visible();
            Some(zenui_runtime::AnchorFact::new(
                subscription.receiver(),
                anchor,
                subscription.relation_revision(),
                sequence,
                visible,
            ))
        })
        .collect();
    match host.runtime.dispatch_anchor_facts(Some(window.ctx), &facts) {
        Ok(report) => {
            if !report.errors().is_empty() {
                // 事实动作已经生效；处理器失败只进入诊断，不打断后续绘制。
                host.note_window_diagnostic(
                    key,
                    format!("anchor fact delivery failed: {:?}", report.errors()),
                );
            }
            report.changed()
        }
        Err(error) => {
            host.note_window_diagnostic(key, format!("anchor fact delivery failed: {error}"));
            false
        }
    }
}

impl Host {
    /// 返回窗口当前发布的只读辅助功能树（惰性模式下按需由最新提交场景派生）。
    ///
    /// 隐藏窗口、关闭中的窗口以及尚未提交场景的窗口没有发布树，返回
    /// `None`。该入口供隐藏 smoke 与测试检查树形状；可见窗口的 UIA 结果以
    /// Inspect 为准。
    pub fn accessibility_tree(&self, key: &str) -> Option<Arc<AccessibilityTree>> {
        let window = self.windows.get(key)?;
        if window.a11y_suppressed
            || window.close_requested
            || !self.runtime.window_visible(window.ctx)
        {
            return None;
        }
        if let (Some(snapshot), Some(scene)) =
            (window.committed_snapshot.as_ref(), window.scene.as_ref())
            && snapshot.revision() == scene.cache_key().snapshot_revision()
        {
            publish_accessibility_for(window, snapshot, scene);
        }
        window.accessibility.tree()
    }

    /// `WM_GETOBJECT` 的 provider 交付；首次收到时激活窗口无障碍持续发布并按需派生当前树。
    pub(in crate::host) fn accessibility_provider(
        &mut self,
        hwnd: HWND,
    ) -> Option<IRawElementProviderSimple> {
        self.ensure_ole().ok()?;
        let key = self.key_for(hwnd)?;
        let visible = self.windows.get(key).is_some_and(|w| {
            !w.a11y_suppressed && !w.close_requested && self.runtime.window_visible(w.ctx)
        });
        if !visible {
            return None;
        }
        let window = self.windows.get_mut(key)?;
        window.uia_active = true;
        if let (Some(snapshot), Some(scene)) =
            (window.committed_snapshot.as_ref(), window.scene.as_ref())
            && snapshot.revision() == scene.cache_key().snapshot_revision()
        {
            publish_accessibility_for(window, snapshot, scene);
        }
        window.accessibility.tree()?;
        Some(accessibility::fragment_root(&window.accessibility))
    }

    /// 隐藏与关闭中的窗口不发布可访问性树；缓存的 provider 解析失败。
    ///
    /// 稳态无变化时直接原位检查，零堆分配。
    pub(in crate::host) fn sync_accessibility(&mut self) {
        for window in self.windows.values_mut() {
            let live = !window.close_requested && self.runtime.window_visible(window.ctx);
            if !live
                && (window.accessibility.tree().is_some()
                    || window.a11y_published_meta.borrow().is_some())
            {
                window.accessibility.clear();
                *window.a11y_published_meta.borrow_mut() = None;
            }
        }
    }

    /// 在窗口对应的 UI 线程上逐条执行 provider 排队的动作，并在每条之后结算请求。
    ///
    /// 每个动作都是独立 turn：处理器排队的窗口/会话请求先结算，下一条动作
    /// 才能看到隐藏、关闭或新内容。动作失败保留为宿主错误，但已应答的动作
    /// 不会被丢弃；报告内的 turn 错误转成可恢复诊断。
    pub(in crate::host) fn run_queued_accessibility_actions(&mut self, hwnd: HWND) {
        let Some(key) = self.key_for(hwnd) else {
            return;
        };
        while let Some(action) = self
            .windows
            .get_mut(key)
            .and_then(|window| window.accessibility.take_next_action())
        {
            let result = self.with_window(key, |host, window| {
                host.run_accessibility_action(window, action)
            });
            if let Err(error) = result {
                self.deferred_error.get_or_insert(error);
                break;
            }
            if let Err(error) = self.settle_requests() {
                self.deferred_error.get_or_insert(error);
                break;
            }
        }
        if let Err(error) = self.repaint_changed_windows() {
            self.deferred_error.get_or_insert(error);
        }
    }

    /// 测试入口：按 FIFO 执行窗口队列，不结算窗口请求。
    #[cfg(test)]
    pub(in crate::host) fn run_accessibility_actions(
        &mut self,
        window: &mut WindowHost,
    ) -> Result<(), HostError> {
        while let Some(action) = window.accessibility.take_next_action() {
            self.run_accessibility_action(window, action)?;
        }
        Ok(())
    }

    /// 执行一条辅助技术动作；Node 动作重验最新树，Scroll 先刷新输入场景。
    ///
    /// provider 已按调用时的树过滤过一次；这里重新读取运行时快照，覆盖排队期间
    /// 的卸载、禁用、隐藏与组合状态变化。被拒绝的动作是正常的竞态结果，不产生
    /// 宿主错误；Runtime 的命令路径还会再验证 Node ID 与窗口状态。
    pub(in crate::host) fn run_accessibility_action(
        &mut self,
        window: &mut WindowHost,
        action: ProviderAction,
    ) -> Result<(), HostError> {
        match action {
            ProviderAction::Scroll(request) => {
                if request.runtime != window.ctx.runtime_id()
                    || request.activation != window.ctx.activation_id()
                {
                    return Ok(());
                }
                // 前一条动作可能已经提交了行或尺寸变化；先按最新快照与
                // 行窗口重建输入场景，滚动才会使用新的内容范围。
                self.refresh_input_scene(window)?;
                self.apply_accessibility_scroll(window, request.target, request.command);
            }
            ProviderAction::ScrollItem(request) => {
                if request.runtime != window.ctx.runtime_id()
                    || request.activation != window.ctx.activation_id()
                {
                    return Ok(());
                }
                self.refresh_input_scene(window)?;
                self.scroll_item_into_view(window, request.node);
            }
            ProviderAction::Node(request) => {
                if !Self::action_is_current(window, &request) {
                    return Ok(());
                }
                // 隐藏、等待关闭确认或原生禁用的窗口拒绝所有写动作。
                if !self.window_accepts_host_input(window) {
                    return Ok(());
                }
                let node = request.action.node();
                // NodeId 必须来自本 runtime；旧窗口或其它 runtime 的目标按竞态丢弃。
                if node.runtime_id() != window.ctx.runtime_id() {
                    return Ok(());
                }
                let Ok(snapshot) = self.runtime.presentation_of(window.ctx) else {
                    return Ok(());
                };
                let Some(element) = snapshot.node(node) else {
                    return Ok(());
                };
                if element.disabled() {
                    return Ok(());
                }
                // aria-disabled 元素保持可聚焦以供屏幕阅读器浏览，但拒绝执行交互写动作。
                if element.aria_disabled() && !matches!(request.action, UiAction::SetFocus { .. }) {
                    return Ok(());
                }
                let is_set_focus = matches!(request.action, UiAction::SetFocus { .. });
                let dispatched = match request.action {
                    UiAction::Invoke { .. } => {
                        if !element.semantics().has_action(SnapshotAction::Click) {
                            return Ok(());
                        }
                        self.runtime.click_node(node)
                    }
                    UiAction::Toggle { .. } => {
                        let Some(checked) = element.toggle_state() else {
                            return Ok(());
                        };
                        if !element.semantics().has_action(SnapshotAction::Change)
                            || element.read_only()
                        {
                            return Ok(());
                        }
                        // 部分选中的下一个状态是开启，而不是布尔取反。
                        let indeterminate =
                            element.semantics().state(SnapshotState::Indeterminate) == Some(true);
                        let next = indeterminate || !checked;
                        self.runtime.change_node(node, next)
                    }
                    UiAction::ReplaceValue { text, .. } => {
                        // 组合中的输入可读但拒绝整体替换，也不取消组合。
                        let editable = element.semantics().has_action(SnapshotAction::Input)
                            && element
                                .edit()
                                .is_some_and(|edit| edit.composition().is_none());
                        if !editable {
                            return Ok(());
                        }
                        self.runtime.replace_text_node(node, &text)
                    }
                    UiAction::SetSelection { anchor, focus, .. } => {
                        let editable = element.semantics().has_action(SnapshotAction::Input)
                            && element
                                .edit()
                                .is_some_and(|edit| edit.composition().is_none());
                        if !editable {
                            return Ok(());
                        }
                        self.runtime.set_selection_node(node, anchor, focus)
                    }
                    UiAction::SetFocus { .. } => {
                        #[cfg(test)]
                        let foreground = window
                            .foreground
                            .unwrap_or_else(|| accessibility::window_is_foreground(window.hwnd()));
                        #[cfg(not(test))]
                        let foreground = accessibility::window_is_foreground(window.hwnd());
                        if !element.semantics().focusable() || !foreground {
                            return Ok(());
                        }
                        self.runtime
                            .focus_node_with_origin(node, zenui_runtime::FocusOrigin::Accessibility)
                    }
                    UiAction::SelectItem {
                        container,
                        operation,
                        ..
                    } => {
                        // 选择是应用持有的类型化状态：目标必须仍声明 selected
                        // 且挂载 change；多选方法还要求容器仍声明多选。
                        let Some(selected) = element.semantics().state(SnapshotState::Selected)
                        else {
                            return Ok(());
                        };
                        if !element.semantics().has_action(SnapshotAction::Change)
                            || element.read_only()
                        {
                            return Ok(());
                        }
                        if operation.needs_multiple() {
                            let Some(container) = container else {
                                return Ok(());
                            };
                            let multi = snapshot.node(container).and_then(|node| {
                                node.semantics().state(SnapshotState::MultiSelectable)
                            }) == Some(true);
                            if !multi {
                                return Ok(());
                            }
                        }
                        // Select 的 UIA 语义是排他选择：先让容器里其它仍选中
                        // 且可写的项走各自的 change handler 取消选中。容器拥有
                        // 的选择项可以是行下的单元格（网格），因此按发布树解析
                        // 归属，再逐项在当前快照里重验。
                        if operation == SelectionOperation::Select
                            && let Some(container) = container
                            && let Some(tree) = window.accessibility.tree()
                        {
                            for item in tree.selection_item_ids(container) {
                                if item == node {
                                    continue;
                                }
                                let Some(child) = snapshot.node(item) else {
                                    continue;
                                };
                                if child.disabled()
                                    || child.aria_disabled()
                                    || child.semantics().state(SnapshotState::Selected)
                                        != Some(true)
                                    || !child.semantics().has_action(SnapshotAction::Change)
                                {
                                    continue;
                                }
                                // 项被竞态拒绝是正常的；继续清理其余项。
                                if self
                                    .runtime
                                    .change_node_with_subject(item, false, ChangeSubject::Selected)
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        if selected == operation.desired() {
                            return Ok(());
                        }
                        self.runtime.change_node_with_subject(
                            node,
                            operation.desired(),
                            ChangeSubject::Selected,
                        )
                    }
                    UiAction::ExpandCollapse { expanded, .. } => {
                        // 目标是显式状态而不是 toggle：最新状态已成立时成功
                        // 返回，不再派发反向变化。
                        let Some(current) = element.semantics().state(SnapshotState::Expanded)
                        else {
                            return Ok(());
                        };
                        if !element.semantics().has_action(SnapshotAction::Change) {
                            return Ok(());
                        }
                        if current == expanded {
                            return Ok(());
                        }
                        self.runtime.change_node_with_subject(
                            node,
                            expanded,
                            ChangeSubject::Expanded,
                        )
                    }
                    UiAction::SetRangeValue { value, .. } => {
                        // 重验使用与发布相同的派生：目标可能已经改成只读、
                        // 移除范围或缩小边界。
                        let Some(range) = range_value_of(element) else {
                            return Ok(());
                        };
                        if range.read_only()
                            || !element.semantics().has_action(SnapshotAction::Input)
                        {
                            return Ok(());
                        }
                        let Some(value) = range.snap(value) else {
                            return Ok(());
                        };
                        self.runtime.set_value_node(node, &value.to_string())
                    }
                };
                match dispatched {
                    Ok(report) => {
                        if is_set_focus && let Ok(rt_fv) = self.runtime.focus_visible_in(window.ctx)
                        {
                            window.last_runtime_focus_visible = rt_fv;
                            if window.keyboard_modality != rt_fv {
                                window.keyboard_modality = rt_fv;
                                window.paint_requested = true;
                                super::super::bump_env_generation(window);
                            }
                        }
                        // 无障碍动作也是用户输入：处理器结算的焦点或 caret 与服务端点击
                        // 同样需要显露。
                        window.reveal_requested |= report.reveal().needs_reveal();
                        for error in report.errors() {
                            self.note_window_diagnostic(
                                window.ctx.key(),
                                format!("accessibility action failed: {error}"),
                            );
                        }
                    }
                    Err(error) => ignore_expected_dispatch::<()>(Err(error))?,
                }
            }
        }
        Ok(())
    }

    /// 队列动作必须属于当前窗口 activation；旧窗口遗留的请求直接丢弃。
    pub(in crate::host) fn action_is_current(
        window: &WindowHost,
        request: &UiActionRequest,
    ) -> bool {
        let (runtime, activation) = window.accessibility.identity();
        request.runtime == runtime && request.activation == activation
    }
}
