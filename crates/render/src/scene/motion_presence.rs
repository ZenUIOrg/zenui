//! S06 统一渲染器托管 Presence 状态机（Scheme P3：原子入场 + 活体布局 `inert` 退出幽灵）。
//!
//! - 入场：驱动 `@starting-style`、`data-starting-style`、`data-entering`，全部有限入场动画结束后移除
//!   `data-entering` 并向宿主报告一次进入完成（触发 `on:enterfinished`）；
//! - 退出：仅对 O(1) 门控命中的 Presence 元素（样式集声明了 `[data-ending-style]` 或 `[data-exiting]`）
//!   保留最近一帧的不可变 [`SnapshotElement`] 子树及卸载前父级继承上下文；卸载时自顶向下合并嵌套退出根，
//!   注入 `data-exiting` + `data-ending-style`，干跑确认存在至少一条有限退出过渡/关键帧后创建活体布局
//!   `inert` 退出幽灵；
//! - 退出幽灵每帧执行真实 `Resolve -> Animate -> Taffy -> Emit`，支持高度折叠（`h-0`）、网格
//!   `1fr -> 0fr` 与子动画，但只嫁接到 `DisplayList` 末尾（`scene_element_idx = None`），绝不进入
//!   `Scene::elements`、命中测试、焦点或 UIA；
//! - 无限循环子动画绝不阻塞退出完成；退出中途同节点重新挂载时取消幽灵、保留 `MotionEngine` 轨道实现
//!   平滑反转，并补记重入完成信号；单侧 Presence `<overlay>` 的另一侧生命周期事件同样完整交付。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_presentation::{
    NodeId, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotValue,
};
use zenui_style::cascade::{ComputedStyle, Environment, LogicalSiblingPosition, SheetRef};

use crate::layout::geometry::{Point, Viewport};
use crate::text::TextShaper;

use super::build::{GhostFixedCb, GhostRootContext};
use super::cascade_tree::RetainedCascadeTree;
use super::interaction::{InteractionPaths, SceneEnv};
use super::layout_overlay::{GhostAnchorShift, OverlayGhostState};
use super::motion::{Motion, PaintMatrix, graft_mini_scene_as_exit};
use super::motion_engine::{MotionEngine, MotionKey};
use super::motion_pass::{apply_pre_layout_motion_for_ghost, is_closed_overlay};
use super::retained::RetainedLayout;
use super::{Scene, SceneError};

/// 单个具备退出样式的活跃元素在最近一帧保留的不可变快照、父级继承上下文与几何锚点。
#[derive(Clone)]
pub(super) struct PresenceLiveRecord {
    pub(super) element: Arc<SnapshotElement>,
    pub(super) parent_id: Option<NodeId>,
    pub(super) detached: bool,
    pub(super) parent_computed: Option<Arc<ComputedStyle>>,
    pub(super) ancestor_components: Vec<SheetRef>,
    pub(super) ancestor_utilities: Vec<SheetRef>,
    pub(super) sibling_position: Option<LogicalSiblingPosition>,
    pub(super) last_origin: Point,
    pub(super) last_fixed_static_origin: Point,
    pub(super) last_parent_size: (f32, f32),
    pub(super) ancestors: Vec<NodeId>,
    pub(super) overlay_state: Option<OverlayGhostState>,
    pub(super) fixed_cb: Option<GhostFixedCb>,
}

/// 单个正在执行活体布局退出动画的 `inert` 幽灵子树。
#[derive(Clone)]
struct ExitingPresenceGhost {
    root_id: NodeId,
    /// 一并离场且归入本幽灵合并退出的后代 Presence 节点 ID（完成/中止/重入时统一交付生命周期）。
    covered_departed: Vec<NodeId>,
    exit_snapshot: PresentationSnapshot,
    subtree_keys: Vec<MotionKey>,
    parent_id: Option<NodeId>,
    detached: bool,
    parent_computed: Option<Arc<ComputedStyle>>,
    ancestor_components: Vec<SheetRef>,
    ancestor_utilities: Vec<SheetRef>,
    sibling_position: Option<LogicalSiblingPosition>,
    last_origin: Point,
    last_fixed_static_origin: Point,
    /// 首个可见帧确定的微场景视口发射原点补偿（普通流/浮层与 `position: fixed` 静态轴隔离锁存）。
    anchor_shift: GhostAnchorShift,
    last_parent_size: (f32, f32),
    ancestors: Vec<NodeId>,
    overlay_state: Option<OverlayGhostState>,
    fixed_cb: Option<GhostFixedCb>,
    finite_deadline_ms: Option<f64>,
}

/// 事务性检查点（供悬停收敛回滚使用）。
#[derive(Clone)]
pub(super) struct MotionPresenceCheckpoint {
    entering_nodes: HashSet<NodeId>,
    live_exit_records: HashMap<NodeId, PresenceLiveRecord>,
    live_presence_overlays: HashSet<NodeId>,
    rescued_reentries: HashSet<NodeId>,
    exiting_ghosts: Vec<ExitingPresenceGhost>,
    entered: Vec<NodeId>,
    exited: Vec<NodeId>,
}

/// 渲染器托管 Presence 生命周期管理器。
#[derive(Default)]
pub(super) struct MotionPresence {
    /// 当前仍处于 `data-entering` 阶段的活跃节点集合。
    entering_nodes: HashSet<NodeId>,
    /// 上一帧带有 `[data-ending-style]` / `[data-exiting]` 依赖的活跃元素快照记录。
    live_exit_records: HashMap<NodeId, PresenceLiveRecord>,
    /// 上一帧处于打开状态且由 S06 Presence 托管（含仅声明入场或仅声明退场的单侧）的 `<overlay>` 集合。
    live_presence_overlays: HashSet<NodeId>,
    /// 本帧从活跃退出幽灵中途重入而撤销幽灵的节点集合（保留平滑反转轨道，同时补发 `on:enterfinished`）。
    rescued_reentries: HashSet<NodeId>,
    /// 当前存活的 `inert` 活体布局退出幽灵列表（按退出开始顺序确定性排列）。
    exiting_ghosts: Vec<ExitingPresenceGhost>,
    /// 本帧完成入场阶段的 Presence 节点。
    entered: Vec<NodeId>,
    /// 本帧完成退场阶段的 Presence 节点。
    exited: Vec<NodeId>,
}

impl MotionPresence {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// 没有任何活跃入场、退出保留记录、托管浮层、重入或退出幽灵时返回 `true`（供 O(K) 增量动效快路径跳过全树扫描）。
    pub(super) fn is_empty(&self) -> bool {
        self.entering_nodes.is_empty()
            && self.live_exit_records.is_empty()
            && self.live_presence_overlays.is_empty()
            && self.rescued_reentries.is_empty()
            && self.exiting_ghosts.is_empty()
            && self.entered.is_empty()
            && self.exited.is_empty()
    }

    pub(super) fn checkpoint(&self) -> MotionPresenceCheckpoint {
        MotionPresenceCheckpoint {
            entering_nodes: self.entering_nodes.clone(),
            live_exit_records: self.live_exit_records.clone(),
            live_presence_overlays: self.live_presence_overlays.clone(),
            rescued_reentries: self.rescued_reentries.clone(),
            exiting_ghosts: self.exiting_ghosts.clone(),
            entered: self.entered.clone(),
            exited: self.exited.clone(),
        }
    }

    pub(super) fn restore(&mut self, cp: MotionPresenceCheckpoint) {
        self.entering_nodes = cp.entering_nodes;
        self.live_exit_records = cp.live_exit_records;
        self.live_presence_overlays = cp.live_presence_overlays;
        self.rescued_reentries = cp.rescued_reentries;
        self.exiting_ghosts = cp.exiting_ghosts;
        self.entered = cp.entered;
        self.exited = cp.exited;
    }

    pub(super) fn clear_all(&mut self) {
        self.entering_nodes.clear();
        self.live_exit_records.clear();
        self.live_presence_overlays.clear();
        self.rescued_reentries.clear();
        self.exiting_ghosts.clear();
        self.entered.clear();
        self.exited.clear();
    }

    pub(super) fn is_entering(&self, id: NodeId) -> bool {
        self.entering_nodes.contains(&id)
    }

    pub(super) fn mark_entering(&mut self, id: NodeId) {
        self.entering_nodes.insert(id);
    }

    pub(super) fn complete_entering(&mut self, id: NodeId) {
        self.entering_nodes.remove(&id);
        if !self.entered.contains(&id) {
            self.entered.push(id);
        }
    }

    pub(super) fn push_entered_immediate(&mut self, id: NodeId) {
        self.entering_nodes.remove(&id);
        if !self.entered.contains(&id) {
            self.entered.push(id);
        }
    }

    pub(super) fn take_rescued_reentry(&mut self, id: NodeId) -> bool {
        self.rescued_reentries.remove(&id)
    }

    pub(super) fn was_live_presence_overlay(&self, id: NodeId) -> bool {
        self.live_presence_overlays.contains(&id)
    }

    pub(super) fn take_entered(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.entered)
    }

    pub(super) fn take_exited(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.exited)
    }

    fn push_exited_unique(&mut self, id: NodeId) {
        if !self.exited.contains(&id) {
            self.exited.push(id);
        }
    }

    fn key_owned_by_surviving_ghost(&self, key: MotionKey) -> bool {
        self.exiting_ghosts
            .iter()
            .any(|g| g.subtree_keys.contains(&key))
    }

    fn retire_ghost(
        &mut self,
        engine: &mut MotionEngine,
        root_id: NodeId,
        covered_departed: &[NodeId],
        keys: &[MotionKey],
    ) {
        for &k in keys {
            if !self.key_owned_by_surviving_ghost(k) {
                engine.remove_node(k);
            }
        }
        self.push_exited_unique(root_id);
        for &cid in covered_departed {
            self.push_exited_unique(cid);
        }
    }

    pub(super) fn collect_ghost_motion_keys(&self, out: &mut HashSet<MotionKey>) {
        for ghost in &self.exiting_ghosts {
            out.extend(ghost.subtree_keys.iter().copied());
        }
    }

    /// 帧初同步 Presence 退出：检测离开活跃快照的 Presence 节点、处理中途重入平滑反转、
    /// 自顶向下合并嵌套退出幽灵、补全单侧 Presence overlay 退场信号与祖先隐藏中止。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_frame(
        &mut self,
        live_ids: &HashSet<NodeId>,
        layout: &RetainedLayout,
        engine: &mut MotionEngine,
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        cascade_env: &Environment,
        animations_enabled: bool,
    ) -> Result<(), SceneError> {
        self.entered.clear();
        self.exited.clear();
        self.rescued_reentries.clear();

        // 1. 中途重入平滑反转：正在退出的节点重新出现在活跃快照中时，立即撤销幽灵且保留
        //    `MotionEngine` 轨道，同时登记 `rescued_reentries`（含合并退出的重入后代）以便反转完成后
        //    交付 `on:enterfinished`；未重新挂载的合并后代立即补发退场完成，非退出后代则清理轨道
        //    以便重新触发 `@starting-style`。
        let mut reopened_ghosts = Vec::new();
        self.exiting_ghosts.retain(|g| {
            if live_ids.contains(&g.root_id) {
                reopened_ghosts.push((
                    g.root_id,
                    g.covered_departed.clone(),
                    g.subtree_keys.clone(),
                ));
                false
            } else {
                true
            }
        });
        for (root_id, covered, keys) in reopened_ghosts {
            self.rescued_reentries.insert(root_id);
            let mut preserved_ids: HashSet<NodeId> = HashSet::from([root_id]);
            for cid in covered {
                if live_ids.contains(&cid) {
                    self.rescued_reentries.insert(cid);
                    preserved_ids.insert(cid);
                } else {
                    self.push_exited_unique(cid);
                }
            }
            for k in keys {
                let eid = match k {
                    MotionKey::Element(id) | MotionKey::Pseudo(id, _) => id,
                };
                if !preserved_ids.contains(&eid) && !self.key_owned_by_surviving_ghost(k) {
                    engine.remove_node(k);
                }
            }
        }

        // 2. 清理已消失或被 `display: none` 隐藏的活跃节点的 `entering_nodes` 标记。
        self.entering_nodes
            .retain(|id| live_ids.contains(id) && !layout.is_in_display_none_subtree(*id));

        // 3. 收集离开活跃快照的退出候选，并按祖先深度升序（父先于子）排序，确保嵌套退出合并为单一幽灵。
        let mut departed: Vec<(usize, NodeId)> = self
            .live_exit_records
            .iter()
            .filter(|(id, _)| !live_ids.contains(id))
            .map(|(&id, rec)| (rec.ancestors.len(), id))
            .collect();
        departed.sort_unstable();
        let departed_set: HashSet<NodeId> = departed.iter().map(|&(_, id)| id).collect();

        // 单侧入场 Presence `<overlay>`（无 `[data-ending-style]`）关闭时不会进入 `live_exit_records`，
        // 仍须在关闭帧立刻报告一次 `exited`，确保 `on:exitfinished` 不丢失。
        let mut single_sided_closed: Vec<NodeId> = self
            .live_presence_overlays
            .iter()
            .copied()
            .filter(|id| !live_ids.contains(id) && !departed_set.contains(id))
            .collect();
        single_sided_closed.sort_unstable();
        for id in single_sided_closed {
            self.push_exited_unique(id);
        }

        for (_, id) in departed {
            let Some(record) = self.live_exit_records.remove(&id) else {
                continue;
            };
            // 仅当祖先幽灵实际拥有本节点的动效键时才合并登记到 `covered_departed`；
            // 后代 `<overlay>` 与其子树均属独立顶层单元，不并入外层幽灵。
            if let Some(owner) = self.exiting_ghosts.iter_mut().find(|g| {
                record.ancestors.contains(&g.root_id)
                    && g.subtree_keys.contains(&MotionKey::Element(id))
            }) {
                if !owner.covered_departed.contains(&id) {
                    owner.covered_departed.push(id);
                }
                continue;
            }
            let hidden_by_ancestor = layout.is_in_display_none_subtree(id)
                || record
                    .ancestors
                    .iter()
                    .any(|&ancestor| layout.is_in_display_none_subtree(ancestor));
            if !animations_enabled || hidden_by_ancestor {
                engine.remove_node(MotionKey::Element(id));
                self.push_exited_unique(id);
                continue;
            }
            let exit_elem = inject_exit_attrs_recursive(&record.element, id, &departed_set);
            let exit_snapshot = PresentationSnapshot::new(
                vec![SnapshotNode::Element(exit_elem)],
                None,
                snapshot.appearance(),
                Vec::new(),
                snapshot.revision(),
            );
            let mut subtree_keys = Vec::new();
            collect_subtree_motion_keys(&exit_snapshot, &mut subtree_keys);

            // 干跑检查是否存在至少一条有限退出动画（保留卸载前父级继承样式、祖先工具表与兄弟序号；无限循环不阻塞）。
            if !dry_run_ghost_has_finite_exit(
                &exit_snapshot,
                record.detached,
                record.parent_computed.as_deref(),
                &record.ancestor_components,
                &record.ancestor_utilities,
                record.sibling_position,
                env,
                cascade_env,
                engine,
            )? {
                self.retire_ghost(engine, id, &[], &subtree_keys);
                continue;
            }

            let new_ghost = ExitingPresenceGhost {
                root_id: id,
                covered_departed: Vec::new(),
                exit_snapshot,
                subtree_keys,
                parent_id: record.parent_id,
                detached: record.detached,
                parent_computed: record.parent_computed,
                ancestor_components: record.ancestor_components,
                ancestor_utilities: record.ancestor_utilities,
                sibling_position: record.sibling_position,
                last_origin: record.last_origin,
                last_fixed_static_origin: record.last_fixed_static_origin,
                anchor_shift: GhostAnchorShift::default(),
                last_parent_size: record.last_parent_size,
                ancestors: record.ancestors,
                overlay_state: record.overlay_state,
                fixed_cb: record.fixed_cb,
                finite_deadline_ms: None,
            };
            // 跨帧退出时保持逻辑祖先早于后代绘制（例如子 `<overlay>` 先关、父 `<overlay>` 后关时，
            // 仍须维持父层在下、子层在上的叠加层序，不因退出先后倒置遮挡）。
            if let Some(pos) = self
                .exiting_ghosts
                .iter()
                .position(|existing| existing.ancestors.contains(&id))
            {
                self.exiting_ghosts.insert(pos, new_ghost);
            } else {
                self.exiting_ghosts.push(new_ghost);
            }
        }

        // 4. 校验已存幽灵：系统关闭动效或任一存活祖先变为 `display: none` 时立即中止并报告退出完成。
        let mut aborted = Vec::new();
        self.exiting_ghosts.retain(|ghost| {
            let hidden = layout.is_in_display_none_subtree(ghost.root_id)
                || ghost
                    .ancestors
                    .iter()
                    .any(|&ancestor| layout.is_in_display_none_subtree(ancestor));
            if !animations_enabled || hidden {
                aborted.push((
                    ghost.root_id,
                    ghost.covered_departed.clone(),
                    ghost.subtree_keys.clone(),
                ));
                false
            } else {
                true
            }
        });
        for (id, covered, keys) in aborted {
            self.retire_ghost(engine, id, &covered, &keys);
        }
        Ok(())
    }

    /// 帧末保留活跃的退出 Presence 节点不可变快照、父级继承上下文与场景坐标，
    /// 同时登记所有活跃的 S06 Presence `<overlay>` 根以保障单侧 Presence 生命周期完整。
    pub(super) fn retain_live_records(
        &mut self,
        scene: &Scene,
        layout: &RetainedLayout,
        snapshot: &PresentationSnapshot,
    ) {
        self.live_exit_records.clear();
        self.live_presence_overlays.clear();
        if !layout.cascade.is_active() {
            return;
        }
        let mut parent_key_map: HashMap<NodeId, zenui_presentation::PresentationKey> =
            HashMap::new();
        for el in snapshot.elements() {
            for child in el.children() {
                if let SnapshotNode::Element(ce) = child {
                    parent_key_map.insert(ce.id(), el.key());
                }
            }
        }
        for element in snapshot.elements() {
            let has_enter = layout.cascade.has_enter_presence(element.key());
            let has_exit = layout.cascade.has_exit_presence(element.key());
            let id = element.id();
            let Some(scene_el) = scene.node(id) else {
                continue;
            };
            if element.tag() == "overlay" && (has_enter || has_exit) {
                self.live_presence_overlays.insert(id);
            }
            if !has_exit {
                continue;
            }
            let parent_id = scene_el.parent();
            let parent_size = parent_id
                .and_then(|pid| scene.node(pid))
                .map_or((scene.viewport().width(), scene.viewport().height()), |p| {
                    (p.content_rect().width, p.content_rect().height)
                });
            let parent_computed = parent_key_map
                .get(&id)
                .and_then(|&pk| layout.cascade.cached(pk))
                .map(|c| Arc::clone(&c.style));
            let ancestor_components = layout.cascade.ancestor_components(element.key()).to_vec();
            let ancestor_utilities = layout.cascade.ancestor_utilities(element.key()).to_vec();
            let sibling_position = layout.cascade.sibling_position(element.key());
            let ancestors = layout.logical_ancestors(id);
            let overlay_state = (element.tag() == "overlay")
                .then(|| scene_el.overlay_ghost_state())
                .flatten();
            debug_assert!(
                element.tag() != "overlay" || overlay_state.is_some(),
                "live intrinsic overlay element must carry placement and measurement caps"
            );
            let fixed_cb = if overlay_state.is_some() {
                None
            } else {
                resolve_live_fixed_cb(scene, layout, id, scene_el.rect(), scene_el.content_rect())
            };
            let last_fixed_static_origin = layout
                .element_node(id)
                .and_then(|start| resolve_taffy_fixed_static_origin(layout, start, None))
                .unwrap_or_else(|| {
                    Point::new(scene_el.content_rect().x, scene_el.content_rect().y)
                });
            self.live_exit_records.insert(
                id,
                PresenceLiveRecord {
                    element: Arc::new(element.clone()),
                    parent_id,
                    detached: parent_key_map.contains_key(&id),
                    parent_computed,
                    ancestor_components,
                    ancestor_utilities,
                    sibling_position,
                    last_origin: Point::new(scene_el.rect().x, scene_el.rect().y),
                    last_fixed_static_origin,
                    last_parent_size: parent_size,
                    ancestors,
                    overlay_state,
                    fixed_cb,
                },
            );
        }
    }

    /// 为全部存活的 `inert` 退出幽灵执行真实 `Resolve -> Animate -> Taffy -> Emit`，
    /// 并将已绘条目嫁接到主场景展示列表末尾（绝不进入 `Scene::elements`/命中/UIA）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_and_graft_ghosts(
        &mut self,
        scene: &mut Scene,
        engine: &mut MotionEngine,
        now_ms: f64,
        env: &SceneEnv,
        viewport: Viewport,
        shaper: &mut TextShaper,
        palette: crate::palette::RenderPalette,
    ) -> Result<(Vec<NodeId>, Option<f64>), SceneError> {
        if self.exiting_ghosts.is_empty() {
            return Ok((Vec::new(), None));
        }
        let mut active_roots = Vec::new();
        let mut max_deadline: Option<f64> = None;
        let mut keep = Vec::with_capacity(self.exiting_ghosts.len());
        let mut retired: Vec<(NodeId, Vec<NodeId>, Vec<MotionKey>)> = Vec::new();
        let ghosts = std::mem::take(&mut self.exiting_ghosts);

        for mut ghost in ghosts {
            let container_size = ghost.overlay_state.is_none().then(|| {
                let (pw, ph) = ghost
                    .parent_id
                    .and_then(|pid| scene.node(pid))
                    .map_or(ghost.last_parent_size, |p| {
                        (p.content_rect().width, p.content_rect().height)
                    });
                (pw.max(1.0), ph.max(1.0))
            });
            let empty_paths = InteractionPaths::default();
            let dummy_motion = Motion::new();
            let Ok((mut mini_layout, _, _)) = RetainedLayout::full_with_root_context(
                &ghost.exit_snapshot,
                viewport,
                env,
                &empty_paths,
                &dummy_motion,
                shaper,
                Some(GhostRootContext {
                    detached: ghost.detached,
                    parent_computed: ghost.parent_computed.clone(),
                    ancestor_components: &ghost.ancestor_components,
                    ancestor_utilities: &ghost.ancestor_utilities,
                    root_sibling_position: ghost.sibling_position,
                    container_size,
                    fixed_cb: ghost.fixed_cb,
                }),
            ) else {
                retired.push((ghost.root_id, ghost.covered_departed, ghost.subtree_keys));
                continue;
            };

            let summary = apply_pre_layout_motion_for_ghost(
                &mut mini_layout,
                engine,
                &ghost.exit_snapshot,
                viewport,
                env,
                now_ms,
                shaper,
            )?;

            if !summary.has_running_finite {
                retired.push((ghost.root_id, ghost.covered_departed, ghost.subtree_keys));
                continue;
            }

            let mut temp_motion = Motion::new();
            let mini_scene = super::layout_overlay::emit_ghost_scene(
                &mut mini_layout,
                &mut temp_motion,
                &ghost.exit_snapshot,
                viewport,
                env,
                &empty_paths,
                shaper,
                palette,
                ghost.root_id,
                ghost.overlay_state,
                ghost.fixed_cb,
                ghost.last_origin,
                ghost.last_fixed_static_origin,
                &mut ghost.anchor_shift,
            )?;

            graft_mini_scene_as_exit(scene, ghost.root_id, &mini_scene, PaintMatrix::IDENTITY);

            active_roots.push(ghost.root_id);
            ghost.finite_deadline_ms = summary.finite_deadline_ms;
            if let Some(d) = summary.finite_deadline_ms {
                max_deadline = Some(max_deadline.map_or(d, |cur| cur.max(d)));
            }
            keep.push(ghost);
        }

        self.exiting_ghosts = keep;
        for (root_id, covered, keys) in retired {
            self.retire_ghost(engine, root_id, &covered, &keys);
        }
        Ok((active_roots, max_deadline))
    }
}

/// 沿存活 Taffy 父链向上查找最近的 `establishes_fixed_cb` 祖先并提取其 padding-box 几何快照。
///
/// Taffy 父链在页面合成根与独立 intrinsic `<overlay>` 根处自然终止，不会跨越浮层顶层边界误捕页面祖先。
fn resolve_live_fixed_cb(
    scene: &Scene,
    layout: &RetainedLayout,
    id: NodeId,
    element_rect: crate::layout::geometry::Rect,
    element_content_rect: crate::layout::geometry::Rect,
) -> Option<GhostFixedCb> {
    let start = layout.element_node(id)?;
    let mut cur = layout.tree.parent(start);
    while let Some(ancestor) = cur {
        if ancestor == layout.root {
            break;
        }
        if layout.tree.establishes_fixed_cb(ancestor)
            && let Some(meta) = layout.meta.get(&ancestor)
            && let super::build::Kind::Element(ancestor_id) = meta.kind
            && let Some(ancestor_el) = scene.node(ancestor_id)
            && let Ok(ancestor_layout) = layout.tree.layout(ancestor)
            && let Ok(ancestor_style) = layout.tree.style(ancestor)
        {
            let pad_w = (ancestor_layout.size.width
                - ancestor_layout.border.left
                - ancestor_layout.border.right)
                .max(0.0);
            let pad_h = (ancestor_layout.size.height
                - ancestor_layout.border.top
                - ancestor_layout.border.bottom)
                .max(0.0);
            let scroll = scene
                .scroll_container(Some(ancestor_id))
                .map_or((0.0, 0.0), |sc| {
                    let off = sc.offset();
                    (off.x() as f32, off.y() as f32)
                });
            let transform = ancestor_el.world_transform.then(PaintMatrix::translate(
                ancestor_layout.border.left - scroll.0,
                ancestor_layout.border.top - scroll.1,
            ));
            // 因为 `ancestor` 是最近 `establishes_fixed_cb` 祖先，两者间无任何中间 CSS 变换；
            // 用双方变换前布局矩形差值直接得到元素在 `ancestor` padding-box 坐标系内的精确局部原点，
            // 并沿 Taffy 包含块链累加未滚动态偏移供提升的 `position: fixed` 后代使用。
            let local_origin = Point::new(
                element_rect.x - (ancestor_el.rect().x - scroll.0 + ancestor_layout.border.left),
                element_rect.y - (ancestor_el.rect().y - scroll.1 + ancestor_layout.border.top),
            );
            let fixed_static_origin =
                resolve_taffy_fixed_static_origin(layout, start, Some(ancestor)).map_or_else(
                    || {
                        Point::new(
                            element_content_rect.x
                                - (ancestor_el.content_rect().x + ancestor_layout.border.left),
                            element_content_rect.y
                                - (ancestor_el.content_rect().y + ancestor_layout.border.top),
                        )
                    },
                    |pt| {
                        Point::new(
                            pt.x - ancestor_layout.border.left,
                            pt.y - ancestor_layout.border.top,
                        )
                    },
                );
            return Some(GhostFixedCb {
                transform,
                local_origin,
                fixed_static_origin,
                size: (pad_w, pad_h),
                direction: ancestor_style.direction,
            });
        }
        cur = layout.tree.parent(ancestor);
    }
    None
}

/// 沿存活 Taffy 包含块链（`hoisted_by` 优先于 `parent`）累加未滚动态布局偏移，
/// 得到元素在目标包含块（`stop_at` 或所属 Taffy 布局根，含页面合成根与无变换 `<overlay>` 根）
/// 坐标系下的静态原点；不混入页面滚动、中间滚动容器或浮层 placement 偏移。
fn resolve_taffy_fixed_static_origin(
    layout: &RetainedLayout,
    start: taffy::NodeId,
    stop_at: Option<taffy::NodeId>,
) -> Option<Point> {
    let mut x = 0.0_f32;
    let mut y = 0.0_f32;
    let mut cur = start;
    for _ in 0..4096 {
        if stop_at.is_some_and(|stop| cur == stop) || cur == layout.root {
            return Some(Point::new(x, y));
        }
        let next = layout
            .tree
            .hoisted_by(cur)
            .or_else(|| layout.tree.parent(cur));
        let Some(next) = next else {
            // `cur` 是独立 `<overlay>` 布局根；存活视口 `fixed` 后代以浮层根偏移 0 为 ICB 原点。
            return stop_at.is_none().then_some(Point::new(x, y));
        };
        let loc = layout.tree.layout(cur).ok()?.location;
        x += loc.x;
        y += loc.y;
        cur = next;
    }
    None
}

/// 递归复制退出节点子树，为退出幽灵根节点及子树内一同离场的嵌套 Presence 节点注入
/// `data-exiting=""` 与 `data-ending-style=""`（移除陈旧入场属性；仅对 `overlay` 标签覆写
/// `open={true}` 以便其在独立幽灵微场景中按真实 Taffy 流式布局参与折叠与退场动画）。
fn inject_exit_attrs_recursive(
    element: &SnapshotElement,
    root_id: NodeId,
    departed_exit_ids: &HashSet<NodeId>,
) -> SnapshotElement {
    let is_overlay = element.tag() == "overlay";
    // 后代 `<overlay>` 是独立顶层 Presence 单元：在祖先幽灵快照内折叠为浅关闭桩节点，
    // 既保持同级兄弟 DOM 序号（`:nth-child` / 相邻兄弟选择器），又彻底隔离其子树与动效键。
    if element.id() != root_id && is_overlay {
        let mut stub_attrs: Vec<SnapshotAttr> = element
            .attrs()
            .iter()
            .filter(|a| {
                !matches!(
                    a.name(),
                    "open"
                        | "data-starting-style"
                        | "data-entering"
                        | "data-exiting"
                        | "data-ending-style"
                )
            })
            .cloned()
            .collect();
        stub_attrs.push(SnapshotAttr::new("open", SnapshotValue::Bool(false)));
        return SnapshotElement::new(
            element.id(),
            element.tag(),
            stub_attrs,
            None,
            element.semantics(),
            Vec::new(),
        )
        .with_style_set(element.style_set())
        .with_inline_decls(element.inline_decls().to_vec());
    }
    let should_inject = element.id() == root_id || departed_exit_ids.contains(&element.id());
    let attrs: Vec<SnapshotAttr> = if should_inject {
        let mut filtered: Vec<SnapshotAttr> = element
            .attrs()
            .iter()
            .filter(|a| {
                !matches!(
                    a.name(),
                    "data-starting-style" | "data-entering" | "data-exiting" | "data-ending-style"
                ) && !(is_overlay && a.name() == "open")
            })
            .cloned()
            .collect();
        filtered.push(SnapshotAttr::new(
            "data-exiting",
            SnapshotValue::Text(String::new()),
        ));
        filtered.push(SnapshotAttr::new(
            "data-ending-style",
            SnapshotValue::Text(String::new()),
        ));
        if is_overlay {
            filtered.push(SnapshotAttr::new("open", SnapshotValue::Bool(true)));
        }
        filtered
    } else {
        element.attrs().to_vec()
    };
    let children: Vec<SnapshotNode> = element
        .children()
        .map(|node| match node {
            SnapshotNode::Element(ce) => {
                SnapshotNode::Element(inject_exit_attrs_recursive(ce, root_id, departed_exit_ids))
            }
            SnapshotNode::Text(t) => SnapshotNode::Text(t.clone()),
        })
        .collect();
    SnapshotElement::new(
        element.id(),
        element.tag(),
        attrs,
        element.edit().cloned(),
        element.semantics(),
        children,
    )
    .with_style_set(element.style_set())
    .with_inline_decls(element.inline_decls().to_vec())
}

fn collect_open_subtree_elements<'a>(
    snapshot: &'a PresentationSnapshot,
    out: &mut Vec<(
        &'a SnapshotElement,
        Option<zenui_presentation::PresentationKey>,
    )>,
) {
    let mut stack: Vec<(
        &'a SnapshotElement,
        Option<zenui_presentation::PresentationKey>,
    )> = Vec::new();
    for root in snapshot.roots().iter().rev() {
        if let SnapshotNode::Element(el) = root
            && !is_closed_overlay(el)
        {
            stack.push((el, None));
        }
    }
    while let Some((el, parent_key)) = stack.pop() {
        out.push((el, parent_key));
        let children: Vec<&SnapshotNode> = el.children().collect();
        for child in children.into_iter().rev() {
            if let SnapshotNode::Element(ce) = child
                && !is_closed_overlay(ce)
            {
                stack.push((ce, Some(el.key())));
            }
        }
    }
}

fn collect_subtree_motion_keys(snapshot: &PresentationSnapshot, out: &mut Vec<MotionKey>) {
    let mut open_elems = Vec::new();
    collect_open_subtree_elements(snapshot, &mut open_elems);
    for (el, _) in open_elems {
        out.push(MotionKey::Element(el.id()));
        out.push(MotionKey::Pseudo(
            el.id(),
            super::pseudo::PseudoSlot::Before,
        ));
        out.push(MotionKey::Pseudo(el.id(), super::pseudo::PseudoSlot::After));
    }
}

#[allow(clippy::too_many_arguments)]
fn dry_run_ghost_has_finite_exit(
    exit_snapshot: &PresentationSnapshot,
    detached: bool,
    root_parent_computed: Option<&ComputedStyle>,
    root_ancestor_components: &[SheetRef],
    root_ancestor_utilities: &[SheetRef],
    root_sibling_position: Option<LogicalSiblingPosition>,
    env: &SceneEnv,
    cascade_env: &Environment,
    engine: &MotionEngine,
) -> Result<bool, SceneError> {
    let empty_paths = InteractionPaths::default();
    let mut cascade = RetainedCascadeTree::build(exit_snapshot, env, &empty_paths, cascade_env);
    if !cascade.is_active() {
        return Ok(false);
    }
    if detached || root_parent_computed.is_some() {
        cascade.mark_detached_subtree(root_sibling_position);
    }
    cascade.prepend_ancestor_components(root_ancestor_components);
    cascade.prepend_ancestor_utilities(root_ancestor_utilities);
    let mut computed_by_key: HashMap<zenui_presentation::PresentationKey, Arc<ComputedStyle>> =
        HashMap::new();
    let mut open_elems = Vec::new();
    collect_open_subtree_elements(exit_snapshot, &mut open_elems);
    for (el, parent_key) in open_elems {
        let Some(facts) = cascade.facts_for(el.key()) else {
            continue;
        };
        let parent_c = parent_key
            .and_then(|pk| computed_by_key.get(&pk))
            .map(Arc::as_ref)
            .or(root_parent_computed);
        let inherited = match parent_c {
            Some(p) => zenui_style::cascade::Inherited::from_parent(p),
            None => zenui_style::cascade::Inherited::root(cascade_env),
        };
        let ephemeral_buf: [(zenui_style::cascade::CustomPropId, &str); 6];
        let ephemeral_slice: &[(zenui_style::cascade::CustomPropId, &str)] =
            if let Some(props) = cascade.overlay_ephemeral_props(el.key()) {
                ephemeral_buf = std::array::from_fn(|i| (props[i].0, props[i].1.as_str()));
                &ephemeral_buf
            } else {
                &[]
            };
        let ancestor_comps = cascade.ancestor_components(el.key());
        let ancestor_utils = cascade.ancestor_utilities(el.key());
        super::cascade_bridge::verify_render_capabilities(
            el.id(),
            el.style_set(),
            ancestor_comps,
            ancestor_utils,
            el.inline_decls(),
            cascade_env.theme_vars.required_caps(),
        )?;
        let mut input = zenui_style::cascade::ResolveInput::new(
            el.style_set(),
            &facts,
            &inherited,
            cascade_env,
            zenui_style::cascade::ThemeGeneration::new(0),
        )
        .with_default_sheets(
            Some(super::defaults::preflight_base_sheet()),
            Some(super::defaults::intrinsic_components_sheet()),
        )
        .with_ancestor_components(ancestor_comps)
        .with_ancestor_utilities(ancestor_utils)
        .with_ephemeral_custom_props(ephemeral_slice);
        if let Some(p) = parent_c {
            input = input.with_parent_style(p);
        }
        let out = match zenui_style::cascade::Resolve::run_with_extra_inline_and_deps(
            input,
            el.inline_decls(),
            None,
        ) {
            Ok(out) => out,
            Err(err @ zenui_style::cascade::ResolveError::UnsupportedRenderCapability { .. }) => {
                return Err(super::cascade_bridge::map_resolve_error(el.id(), err));
            }
            Err(_) => continue,
        };
        super::cascade_bridge::verify_computed_style_capabilities(el.id(), &out.style)?;
        let exit_style = Arc::new(out.style);
        let keyframes = cascade.collect_active_keyframes(el, cascade_env);
        let from_style = engine
            .last_animated(MotionKey::Element(el.id()))
            .map(Arc::as_ref)
            .unwrap_or(exit_style.as_ref());
        if engine.dry_run_has_finite_exit(from_style, &exit_style, &keyframes) {
            return Ok(true);
        }
        computed_by_key.insert(el.key(), exit_style);
    }
    Ok(false)
}

#[cfg(test)]
#[path = "motion_presence_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "motion_presence_ghost_tests.rs"]
mod ghost_tests;
