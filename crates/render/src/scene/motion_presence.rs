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

use super::cascade_tree::RetainedCascadeTree;
use super::interaction::{InteractionPaths, SceneEnv};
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
    pub(super) ancestor_utilities: Vec<SheetRef>,
    pub(super) sibling_position: Option<LogicalSiblingPosition>,
    pub(super) last_origin: Point,
    pub(super) last_parent_size: (f32, f32),
    pub(super) ancestors: Vec<NodeId>,
    pub(super) is_overlay: bool,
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
    ancestor_utilities: Vec<SheetRef>,
    sibling_position: Option<LogicalSiblingPosition>,
    last_origin: Point,
    /// 首帧在幽灵微场景内确定的原点补偿（`last_origin - initial_mini_origin`），避免重复累加外边距。
    anchor_shift: Option<Point>,
    last_parent_size: (f32, f32),
    ancestors: Vec<NodeId>,
    is_overlay: bool,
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
    ) {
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
            // 若任一祖先已为本次/既有退出生成了包含本节点的幽灵，将本节点登记到祖先幽灵的
            // `covered_departed`，既避免双重绘制与 `MotionKey` 冲突，又保证退场/中止/重入事件不丢失。
            if let Some(owner) = self
                .exiting_ghosts
                .iter_mut()
                .find(|g| record.ancestors.contains(&g.root_id))
            {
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
                &record.ancestor_utilities,
                record.sibling_position,
                env,
                cascade_env,
                engine,
            ) {
                self.retire_ghost(engine, id, &[], &subtree_keys);
                continue;
            }

            self.exiting_ghosts.push(ExitingPresenceGhost {
                root_id: id,
                covered_departed: Vec::new(),
                exit_snapshot,
                subtree_keys,
                parent_id: record.parent_id,
                detached: record.detached,
                parent_computed: record.parent_computed,
                ancestor_utilities: record.ancestor_utilities,
                sibling_position: record.sibling_position,
                last_origin: record.last_origin,
                anchor_shift: None,
                last_parent_size: record.last_parent_size,
                ancestors: record.ancestors,
                is_overlay: record.is_overlay,
                finite_deadline_ms: None,
            });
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
                .map(|c| Arc::clone(&c.descendant));
            let ancestor_utilities = layout.cascade.ancestor_utilities(element.key()).to_vec();
            let sibling_position = layout.cascade.sibling_position(element.key());
            let ancestors = layout.logical_ancestors(id);
            self.live_exit_records.insert(
                id,
                PresenceLiveRecord {
                    element: Arc::new(element.clone()),
                    parent_id,
                    detached: parent_key_map.contains_key(&id),
                    parent_computed,
                    ancestor_utilities,
                    sibling_position,
                    last_origin: Point::new(scene_el.rect().x, scene_el.rect().y),
                    last_parent_size: parent_size,
                    ancestors,
                    is_overlay: element.tag() == "overlay",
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
        palette: crate::gpu::RenderPalette,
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
            let (pw, ph) = ghost
                .parent_id
                .and_then(|pid| scene.node(pid))
                .map_or(ghost.last_parent_size, |p| {
                    (p.content_rect().width, p.content_rect().height)
                });
            let mini_vp =
                Viewport::new(pw.max(1.0), ph.max(1.0), viewport.scale()).unwrap_or(viewport);
            let empty_paths = InteractionPaths::default();
            let dummy_motion = Motion::new();
            let Ok((mut mini_layout, _, _)) = RetainedLayout::full_with_root_context(
                &ghost.exit_snapshot,
                mini_vp,
                env,
                &empty_paths,
                &dummy_motion,
                shaper,
                ghost.detached,
                ghost.parent_computed.clone(),
                &ghost.ancestor_utilities,
                ghost.sibling_position,
            ) else {
                retired.push((ghost.root_id, ghost.covered_departed, ghost.subtree_keys));
                continue;
            };

            let summary = apply_pre_layout_motion_for_ghost(
                &mut mini_layout,
                engine,
                &ghost.exit_snapshot,
                mini_vp,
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
                mini_vp,
                env,
                &empty_paths,
                shaper,
                palette,
                ghost.is_overlay,
            )?;

            let shift_pt = match ghost.anchor_shift {
                Some(pt) => pt,
                None => {
                    let mini_origin = mini_scene
                        .node(ghost.root_id)
                        .map_or(Point::ZERO, |el| Point::new(el.rect().x, el.rect().y));
                    let pt = Point::new(
                        ghost.last_origin.x - mini_origin.x,
                        ghost.last_origin.y - mini_origin.y,
                    );
                    ghost.anchor_shift = Some(pt);
                    pt
                }
            };
            let shift = PaintMatrix::translate(shift_pt.x, shift_pt.y);
            graft_mini_scene_as_exit(scene, ghost.root_id, &mini_scene, shift);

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

/// 递归复制退出节点子树，为退出幽灵根节点及子树内一同离场的嵌套 Presence 节点注入
/// `data-exiting=""` 与 `data-ending-style=""`（移除陈旧入场属性；仅对 `overlay` 标签覆写
/// `open={true}` 以便其在独立幽灵微场景中按真实 Taffy 流式布局参与折叠与退场动画）。
fn inject_exit_attrs_recursive(
    element: &SnapshotElement,
    root_id: NodeId,
    departed_exit_ids: &HashSet<NodeId>,
) -> SnapshotElement {
    let should_inject = element.id() == root_id || departed_exit_ids.contains(&element.id());
    if !should_inject && is_closed_overlay(element) {
        return element.clone();
    }
    let is_overlay = element.tag() == "overlay";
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
        zenui_style::StyleList::Shared(Arc::from(element.styles())),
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
    root_ancestor_utilities: &[SheetRef],
    root_sibling_position: Option<LogicalSiblingPosition>,
    env: &SceneEnv,
    cascade_env: &Environment,
    engine: &MotionEngine,
) -> bool {
    let empty_paths = InteractionPaths::default();
    let mut cascade = RetainedCascadeTree::build(exit_snapshot, env, &empty_paths, cascade_env);
    if !cascade.is_active() {
        return false;
    }
    if detached || root_parent_computed.is_some() {
        cascade.mark_detached_subtree(root_sibling_position);
    }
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
        .with_ancestor_utilities(cascade.ancestor_utilities(el.key()));
        if let Some(p) = parent_c {
            input = input.with_parent_style(p);
        }
        let Ok(out) = zenui_style::cascade::Resolve::run_with_coexistence_and_deps(
            input,
            zenui_style::cascade::LegacyCoexistence::EMPTY,
            el.inline_decls(),
            None,
        ) else {
            continue;
        };
        let exit_style = Arc::new(out.style);
        let keyframes = cascade.collect_active_keyframes(el, cascade_env);
        let from_style = engine
            .last_animated(MotionKey::Element(el.id()))
            .map(Arc::as_ref)
            .unwrap_or(exit_style.as_ref());
        if engine.dry_run_has_finite_exit(from_style, &exit_style, &keyframes) {
            return true;
        }
        computed_by_key.insert(el.key(), exit_style);
    }
    false
}

#[cfg(test)]
#[allow(unused_braces)]
mod tests {
    use super::super::{DisplayPayload, SceneCache};
    use super::*;
    use zenui::prelude::*;
    use zenui_style::Color;

    #[test]
    fn detached_ghost_inherits_parent_color_font_and_starting_style_clears_paint_visuals() {
        #[component]
        fn GhostInheritAndResetApp() -> MountResult<MountPlan> {
            let open = signal(true);
            css! {
                .parent-theme {
                    color: rgb(12, 180, 90);
                    font-size: 20px;
                }
                .outer-exit {
                    width: 120px;
                    height: 60px;
                    opacity: 1;
                    box-shadow: 0px 8px 16px rgb(0, 0, 0);
                    filter: blur(4px);
                    transition: opacity 200ms linear, box-shadow 200ms linear, filter 200ms linear;
                    @starting-style {
                        box-shadow: none;
                        filter: none;
                    }
                }
                .outer-exit[data-ending-style] {
                    opacity: 0;
                }
                .inner-exit {
                    width: 60px;
                    height: 30px;
                    opacity: 1;
                    transition: opacity 150ms linear;
                }
                .inner-exit[data-ending-style] {
                    opacity: 0;
                }
            }
            view! {
                <view style="width: 300px; height: 200px" class="parent-theme">
                    <button aria:label="Close" on:click={move || open.set(false)}>"C"</button>
                    <Show when={move || open.get()}>
                        <view aria:label="Outer" class="outer-exit">
                            <view aria:label="Inner" class="inner-exit">
                                <text>"GhostText"</text>
                            </view>
                        </view>
                    </Show>
                </view>
            }
        }

        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(|| view! { <GhostInheritAndResetApp /> })
            .expect("mount");
        let mut cache = SceneCache::new();
        let env = SceneEnv::default();
        let paths = InteractionPaths::default();
        let vp = Viewport::new(300.0, 200.0, 1.0).expect("vp");

        let snap0 = runtime.presentation().expect("snap0");
        let outer_id = snap0.find_label("Outer").unwrap().id();
        let inner_id = snap0.find_label("Inner").unwrap().id();

        // 1. 首帧 `@starting-style` 必须清空目标态 `PaintVisuals` 的 `box_shadows` 与 `filter_ops`。
        let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
        let outer_paint = s0
            .display_list()
            .items
            .iter()
            .find_map(|item| match &item.payload {
                DisplayPayload::Element { element, .. } if element.id == outer_id => Some(element),
                _ => None,
            })
            .expect("outer paint element");
        assert!(
            outer_paint
                .paint_visuals
                .as_deref()
                .and_then(|v| v.box_shadows.as_deref())
                .is_none_or(<[_]>::is_empty),
            "starting-style box-shadow: none must clear PaintVisuals::box_shadows at t=0"
        );
        assert!(
            outer_paint
                .paint_visuals
                .as_deref()
                .and_then(|v| v.filter_ops.as_deref())
                .is_none_or(<[_]>::is_empty),
            "starting-style filter: none must clear PaintVisuals::filter_ops at t=0"
        );

        // 2. 卸载合并幽灵必须保留卸载前父级 `color` 与 `font-size`，且 `Inner` 在展示列表中仅出现一次（无重复幽灵）。
        cache.advance(std::time::Duration::from_millis(220));
        let _ = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("settled");
        runtime.click_label("Close").expect("close");
        let snap1 = runtime.presentation().expect("snap1");
        let s1 = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("exit0");
        let inner_ghosts: Vec<_> = s1
            .display_list()
            .items
            .iter()
            .filter_map(|item| match &item.payload {
                DisplayPayload::Element { element, .. } if element.id == inner_id => Some(element),
                _ => None,
            })
            .collect();
        assert_eq!(
            inner_ghosts.len(),
            1,
            "merged nested exiting ghost must emit inner element exactly once"
        );
        assert_eq!(
            inner_ghosts[0].resolved.text_color(),
            Some(Color::Literal([12, 180, 90, 255])),
            "detached exiting ghost must inherit parent text color"
        );
        assert!(
            (inner_ghosts[0].resolved.text_style().size - 20.0).abs() < 0.1,
            "detached exiting ghost must inherit parent font-size"
        );
    }

    #[test]
    fn current_color_transitions_partial_borders_pseudo_inherit_and_detached_nth_child() {
        use std::time::Duration;
        use zenui_style::cascade::BorderStyleVal;

        use super::super::paint_visuals::{DynamicColorOverride, IconPaint};

        #[component]
        fn PaintAndGhostApp() -> MountResult<MountPlan> {
            let active = signal(false);
            let show_mid = signal(true);
            css! {
                @keyframes deco-kf {
                    from { text-decoration-color: rgb(255, 0, 0); }
                    to { text-decoration-color: rgb(0, 255, 0); }
                }
                .cc-link {
                    color: rgb(0, 0, 255);
                    text-decoration-line: underline;
                    text-decoration-color: currentColor;
                    caret-color: currentColor;
                    accent-color: currentColor;
                    fill: currentColor;
                    stroke: color-mix(in srgb, currentColor 50%, rgb(255, 255, 255));
                    transition: text-decoration-color 200ms linear 50ms,
                                caret-color 200ms linear 50ms,
                                accent-color 200ms linear 50ms,
                                fill 200ms linear 50ms,
                                stroke 200ms linear 50ms;
                    @starting-style {
                        text-decoration-color: rgb(255, 0, 0);
                        caret-color: rgb(255, 0, 0);
                        accent-color: rgb(255, 0, 0);
                        fill: rgb(255, 0, 0);
                        stroke: rgb(255, 0, 0);
                    }
                }
                .kf-deco {
                    color: rgb(0, 0, 255);
                    text-decoration-line: underline;
                    animation: deco-kf 200ms linear;
                }
                .grad-cc {
                    width: 60px;
                    height: 30px;
                    color: rgb(255, 0, 0);
                    background-image: linear-gradient(currentColor, rgb(255, 255, 255));
                    transition: color 200ms linear;
                }
                .grad-cc[data-active="true"] {
                    color: rgb(0, 0, 255);
                }
                .partial-style {
                    width: 60px;
                    height: 30px;
                    border-width: 2px;
                    border-style: dashed;
                    border-top-style: solid;
                    transition: border-top-style 200ms linear allow-discrete;
                }
                .partial-style[data-active="true"] {
                    border-top-style: dotted;
                }
                .btn-all-color {
                    border-width: 2px;
                    border-color: rgb(0, 255, 0);
                    border-top-color: rgb(255, 0, 0);
                    transition: border-top-color 200ms linear;
                }
                .btn-all-color[data-active="true"] {
                    border-top-color: rgb(0, 0, 255);
                }
                .btn-top-only {
                    border-top-color: rgb(255, 0, 0);
                    transition: border-top-color 200ms linear;
                }
                .btn-top-only[data-active="true"] {
                    border-top-color: rgb(0, 0, 255);
                }
                .inherit-input {
                    width: 140px;
                    height: 32px;
                    color: rgb(255, 0, 0);
                    font-size: 16px;
                    transition: color 200ms linear, font-size 200ms linear;
                }
                .inherit-input[data-active="true"] {
                    color: rgb(0, 0, 255);
                    font-size: 32px;
                }
                .inherit-input::placeholder {
                    color: inherit;
                    opacity: 0.8;
                }
                .inherit-input::selection {
                    color: inherit;
                    background-color: rgb(17, 34, 51);
                }
                .ph-italic-input {
                    width: 140px;
                    height: 36px;
                    font-size: 16px;
                    transition: font-size 200ms linear;
                }
                .ph-italic-input[data-active="true"] {
                    font-size: 32px;
                }
                .ph-italic-input::placeholder {
                    font-style: italic;
                    font-weight: 700;
                }
                .sel-bg-inherit {
                    width: 140px;
                    height: 32px;
                    background-color: rgb(255, 0, 0);
                }
                .sel-bg-inherit::selection {
                    background-color: inherit;
                }
                .ghost-row {
                    width: 60px;
                    height: 20px;
                    opacity: 1;
                    background-color: rgb(100, 100, 100);
                    transition: opacity 200ms linear;
                }
                .ghost-row:first-child { background-color: rgb(255, 0, 0); }
                .ghost-row:last-child { background-color: rgb(0, 255, 0); }
                .ghost-row:only-child { opacity: 0.1; }
                .ghost-row:nth-child(2n) { background-color: rgb(0, 0, 255); }
                .ghost-row[data-ending-style] { opacity: 0; }
            }
            view! {
                <view style="width: 400px; height: 400px">
                    <button aria:label="Act" on:click={move || active.set(true)}>"A"</button>
                    <button aria:label="DropMid" on:click={move || show_mid.set(false)}>"D"</button>
                    <view aria:label="CcLink" class="cc-link" />
                    <view aria:label="KfDeco" class="kf-deco" />
                    <view aria:label="GradCc" class="grad-cc" data:active={move || active.get().to_string()} />
                    <view aria:label="PartialStyle" class="partial-style" data:active={move || active.get().to_string()} />
                    <button aria:label="BtnAll" class="btn-all-color" data:active={move || active.get().to_string()}>"B1"</button>
                    <button aria:label="BtnTop" class="btn-top-only" data:active={move || active.get().to_string()}>"B2"</button>
                    <text-input aria:label="InheritInput" class="inherit-input" data:active={move || active.get().to_string()} placeholder="ph" value="" />
                    <text-input aria:label="PhItalicInput" class="ph-italic-input" data:active={move || active.get().to_string()} placeholder="ph" value="" />
                    <text-input aria:label="SelBgInherit" class="sel-bg-inherit" value="hello" />
                    <view>
                        <view aria:label="Item1" class="ghost-row" />
                        <Show when={move || show_mid.get()}>
                            <view aria:label="Item2" class="ghost-row" />
                        </Show>
                        <view aria:label="Item3" class="ghost-row" />
                    </view>
                </view>
            }
        }

        fn find_paint(scene: &Scene, id: NodeId) -> &super::super::PaintElement {
            scene
                .display_list()
                .items
                .iter()
                .find_map(|item| match &item.payload {
                    DisplayPayload::Element { element, .. } if element.id == id => {
                        Some(element.as_ref())
                    }
                    _ => None,
                })
                .expect("paint element")
        }

        let mut runtime = Runtime::with_clock(FakeClock::new());
        runtime
            .mount(|| view! { <PaintAndGhostApp /> })
            .expect("mount");
        let mut cache = SceneCache::new();
        let env = SceneEnv::default();
        let paths = InteractionPaths::default();
        let vp = Viewport::new(400.0, 400.0, 1.0).expect("vp");

        let snap0 = runtime.presentation().expect("snap0");
        let cc_id = snap0.find_label("CcLink").unwrap().id();
        let kf_id = snap0.find_label("KfDeco").unwrap().id();
        let grad_id = snap0.find_label("GradCc").unwrap().id();
        let pstyle_id = snap0.find_label("PartialStyle").unwrap().id();
        let btn_all_id = snap0.find_label("BtnAll").unwrap().id();
        let btn_top_id = snap0.find_label("BtnTop").unwrap().id();
        let inherit_in_id = snap0.find_label("InheritInput").unwrap().id();
        let ph_italic_id = snap0.find_label("PhItalicInput").unwrap().id();
        let sel_bg_id = snap0.find_label("SelBgInherit").unwrap().id();
        let item2_id = snap0.find_label("Item2").unwrap().id();

        // t=0ms (50ms delay 期)：`CcLink` 全部 5 项须为具体红字面色；`KfDeco` 须为具体红而非 Inherit/CurrentColor。
        let s0 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s0");
        let cc0 = find_paint(&s0, cc_id)
            .paint_visuals
            .as_deref()
            .expect("cc0 pv");
        let red = Color::Literal([255, 0, 0, 255]);
        assert_eq!(
            cc0.text_decoration_color,
            DynamicColorOverride::Literal(red)
        );
        assert_eq!(cc0.caret_color, DynamicColorOverride::Literal(red));
        assert_eq!(cc0.accent_color, DynamicColorOverride::Literal(red));
        assert_eq!(cc0.fill, IconPaint::Color(red));
        assert_eq!(cc0.stroke, IconPaint::Color(red));
        let kf0 = find_paint(&s0, kf_id)
            .paint_visuals
            .as_deref()
            .expect("kf0 pv");
        assert_eq!(
            kf0.text_decoration_color,
            DynamicColorOverride::Literal(red)
        );

        // t=150ms（delay 后 50% 插值中点）：仍须保持具体插值字面色（非 CurrentColor / Inherit / Expr）。
        cache.advance(Duration::from_millis(150));
        let s150 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s150");
        let cc150 = find_paint(&s150, cc_id)
            .paint_visuals
            .as_deref()
            .expect("cc150 pv");
        assert!(matches!(
            cc150.text_decoration_color,
            DynamicColorOverride::Literal(Color::Literal([r, _, b, 255])) if r > 40 && r < 220 && b > 40 && b < 220
        ));
        assert!(matches!(
            cc150.caret_color,
            DynamicColorOverride::Literal(_)
        ));
        assert!(matches!(
            cc150.accent_color,
            DynamicColorOverride::Literal(_)
        ));
        assert!(matches!(cc150.fill, IconPaint::Color(_)));
        assert!(matches!(cc150.stroke, IconPaint::Color(_)));

        // t=300ms（稳态）：恢复符号化 `CurrentColor` / `InheritText` / `Expr`。
        cache.advance(Duration::from_millis(150));
        let s300 = Scene::build_cached(&snap0, vp, &env, &paths, &mut cache).expect("s300");
        let cc300 = find_paint(&s300, cc_id)
            .paint_visuals
            .as_deref()
            .expect("cc300 pv");
        assert!(matches!(
            cc300.text_decoration_color,
            DynamicColorOverride::Inherit | DynamicColorOverride::CurrentColor
        ));
        assert_eq!(cc300.caret_color, DynamicColorOverride::CurrentColor);
        assert_eq!(cc300.accent_color, DynamicColorOverride::CurrentColor);
        assert_eq!(cc300.fill, IconPaint::InheritText);
        assert!(matches!(cc300.stroke, IconPaint::Expr(_)));

        // 触发 active 动画并在 50ms（25%，离散属性保持 `from`）与 100ms（50%）及 250ms（终态）核对真实插值与覆写。
        let grad_before = find_paint(&s300, grad_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.bg_layers.clone())
            .expect("grad before");
        runtime.click_label("Act").expect("act");
        let snap1 = runtime.presentation().expect("snap1");
        let _ = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("a0");
        cache.advance(Duration::from_millis(50));
        let s_qtr = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("a50");

        // 单边 `border-top-style` 在 t=0.25（仍持 `from: solid`）时绝不得覆写其余三边的 `Dashed`。
        let ps_50 = find_paint(&s_qtr, pstyle_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.border_styles)
            .expect("partial border_styles at 25%");
        assert_eq!(ps_50[0], BorderStyleVal::Solid);
        assert_eq!(ps_50[1], BorderStyleVal::Dashed);
        assert_eq!(ps_50[2], BorderStyleVal::Dashed);
        assert_eq!(ps_50[3], BorderStyleVal::Dashed);

        cache.advance(Duration::from_millis(50));
        let s_mid = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("amid");

        // `background-image: linear-gradient(currentColor, ...)` 在 50% 时须既不同于起点红也不同于终态蓝。
        let grad_mid = find_paint(&s_mid, grad_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.bg_layers.clone())
            .expect("grad mid");

        // `<button>` 单边 `border-top-color` 动画保留其余三边显式绿；未设三边时保持 `None`（调色板边框）。
        let btn_all_mid = find_paint(&s_mid, btn_all_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.border_colors)
            .expect("btn all border_colors");
        let green = Some(Color::Literal([0, 255, 0, 255]));
        assert_eq!(btn_all_mid[1], green);
        assert_eq!(btn_all_mid[2], green);
        assert_eq!(btn_all_mid[3], green);
        let bt_mid = find_paint(&s_mid, btn_top_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.border_colors)
            .expect("btn top border_colors");
        assert!(matches!(
            bt_mid[0],
            Some(Color::Literal([r, _, b, 255])) if r > 40 && r < 220 && b > 40 && b < 220
        ));
        assert_eq!(bt_mid[1], None);
        assert_eq!(bt_mid[2], None);
        assert_eq!(bt_mid[3], None);

        // `::placeholder`/`::selection` `color: inherit` 保持 `None` 随动画动态跟随；
        // 部分排版覆写（`font-style: italic; font-weight: 700`）不得冻结源控件动画中的 `font-size`。
        let inherit_pv = find_paint(&s_mid, inherit_in_id)
            .paint_visuals
            .as_deref()
            .expect("inherit pv");
        let ph = inherit_pv.placeholder_visual.as_ref().expect("ph visual");
        assert_eq!(
            ph.color, None,
            "::placeholder color: inherit must stay None"
        );
        assert_eq!(
            ph.typography_override, None,
            "::placeholder without typography overrides must stay None to follow animated font-size"
        );
        let ph_italic_el = find_paint(&s_mid, ph_italic_id);
        let ph_italic_ts = super::super::pseudo::effective_input_text_style(
            true,
            ph_italic_el.resolved,
            ph_italic_el.paint_visuals.as_deref(),
        );
        assert_eq!(ph_italic_ts.weight, 700);
        assert_eq!(
            ph_italic_ts.font_style,
            zenui_style::cascade::FontStyleVal::Italic
        );
        assert!(
            (ph_italic_ts.size - 24.0).abs() < 1.5,
            "::placeholder partial font-style/weight override must inherit animated owner font-size (~24px), got {}",
            ph_italic_ts.size
        );
        let sel = inherit_pv.selection_visual.as_ref().expect("sel visual");
        assert_eq!(sel.color, None, "::selection color: inherit must stay None");
        assert_eq!(
            sel.background_color,
            Some(DynamicColorOverride::Literal(Color::Literal([
                17, 34, 51, 255
            ])))
        );
        let sel_bg = find_paint(&s_mid, sel_bg_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.selection_visual.as_ref())
            .expect("sel bg inherit");
        assert_eq!(
            sel_bg.background_color,
            Some(DynamicColorOverride::Literal(red)),
            "::selection background-color: inherit must keep owner's red background"
        );

        // 推进至稳态并验证 `grad_mid` 确实位于起点红与终态蓝之间（排除目标态短路重言式断言）。
        cache.advance(Duration::from_millis(150));
        let s_end = Scene::build_cached(&snap1, vp, &env, &paths, &mut cache).expect("aend");
        let grad_target = find_paint(&s_end, grad_id)
            .paint_visuals
            .as_deref()
            .and_then(|v| v.bg_layers.clone())
            .expect("grad target");
        assert_ne!(grad_mid, grad_before);
        assert_ne!(
            grad_mid, grad_target,
            "midpoint currentColor gradient must differ from settled target gradient"
        );

        // 卸载列表第 2 项时，脱离幽灵保留卸载前 `:nth-child(2n)`（蓝），不误匹配 `:first-child`/`:last-child`/`:only-child`。
        runtime.click_label("DropMid").expect("drop mid");
        let snap2 = runtime.presentation().expect("snap2");
        let _ = Scene::build_cached(&snap2, vp, &env, &paths, &mut cache).expect("drop0");
        cache.advance(Duration::from_millis(50));
        let s_ghost = Scene::build_cached(&snap2, vp, &env, &paths, &mut cache).expect("drop50");
        let ghost2 = find_paint(&s_ghost, item2_id);
        assert_eq!(
            ghost2.resolved.background(),
            Some(Color::Literal([0, 0, 255, 255])),
            "exiting item #2 ghost must keep :nth-child(2n) blue and never match :first-child/:last-child"
        );
        assert!(
            ghost2.resolved.opacity() > 0.5,
            "exiting item #2 ghost must not jump to :only-child opacity 0.1, got {}",
            ghost2.resolved.opacity()
        );
    }
}
