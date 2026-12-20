//! S06 统一渲染器托管 Presence 状态机（Scheme P3：原子入场 + 活体布局 `inert` 退出幽灵）。
//!
//! - 入场：驱动 `@starting-style`、`data-starting-style`、`data-entering`，全部有限入场动画结束后移除
//!   `data-entering` 并向宿主报告一次进入完成（触发 `on:enterfinished`）；
//! - 退出：仅对 O(1) 门控命中的 Presence 元素（样式集声明了 `[data-ending-style]` 或 `[data-exiting]`）
//!   保留最近一帧的不可变 [`SnapshotElement`] 子树；卸载时注入 `data-exiting` + `data-ending-style`，
//!   干跑确认存在至少一条有限退出过渡/关键帧后创建活体布局 `inert` 退出幽灵；
//! - 退出幽灵每帧执行真实 `Resolve -> Animate -> Taffy -> Emit`，支持高度折叠（`h-0`）、网格
//!   `1fr -> 0fr` 与子动画，但只嫁接到 `DisplayList` 末尾（`scene_element_idx = None`），绝不进入
//!   `Scene::elements`、命中测试、焦点或 UIA；
//! - 无限循环子动画绝不阻塞退出完成；退出中途同节点重新挂载时取消幽灵并保留 `MotionEngine` 轨道实现平滑反转。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use zenui_presentation::{
    NodeId, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotValue,
};
use zenui_style::cascade::{ComputedStyle, Environment};

use crate::layout::geometry::{Point, Viewport};
use crate::text::TextShaper;

use super::cascade_tree::RetainedCascadeTree;
use super::interaction::{InteractionPaths, SceneEnv};
use super::motion::{Motion, PaintMatrix, graft_mini_scene_as_exit};
use super::motion_engine::{MotionEngine, MotionKey};
use super::motion_pass::apply_pre_layout_motion_for_ghost;
use super::retained::RetainedLayout;
use super::{Scene, SceneError};

/// 单个具备退出样式的活跃元素在最近一帧保留的不可变快照与几何锚点。
#[derive(Clone)]
pub(super) struct PresenceLiveRecord {
    pub(super) element: SnapshotElement,
    pub(super) parent_id: Option<NodeId>,
    pub(super) last_origin: Point,
    pub(super) last_parent_size: (f32, f32),
    pub(super) ancestors: Vec<NodeId>,
    pub(super) is_overlay: bool,
}

/// 单个正在执行活体布局退出动画的 `inert` 幽灵子树。
#[derive(Clone)]
struct ExitingPresenceGhost {
    root_id: NodeId,
    exit_snapshot: PresentationSnapshot,
    subtree_keys: Vec<MotionKey>,
    parent_id: Option<NodeId>,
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
            exiting_ghosts: self.exiting_ghosts.clone(),
            entered: self.entered.clone(),
            exited: self.exited.clone(),
        }
    }

    pub(super) fn restore(&mut self, cp: MotionPresenceCheckpoint) {
        self.entering_nodes = cp.entering_nodes;
        self.live_exit_records = cp.live_exit_records;
        self.exiting_ghosts = cp.exiting_ghosts;
        self.entered = cp.entered;
        self.exited = cp.exited;
    }

    pub(super) fn clear_all(&mut self) {
        self.entering_nodes.clear();
        self.live_exit_records.clear();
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

    pub(super) fn take_entered(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.entered)
    }

    pub(super) fn take_exited(&mut self) -> Vec<NodeId> {
        std::mem::take(&mut self.exited)
    }

    pub(super) fn collect_ghost_motion_keys(&self, out: &mut HashSet<MotionKey>) {
        for ghost in &self.exiting_ghosts {
            out.extend(ghost.subtree_keys.iter().copied());
        }
    }

    /// 帧初同步 Presence 退出：检测离开活跃快照的 Presence 节点、处理中途重入平滑反转与祖先隐藏中止。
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

        // 1. 中途重入平滑反转：若正在退出的节点重新出现在活跃快照中，立即撤销幽灵且保留 `MotionEngine` 轨道。
        self.exiting_ghosts
            .retain(|g| !live_ids.contains(&g.root_id));

        // 2. 清理已消失活跃节点的 `entering_nodes` 标记。
        self.entering_nodes.retain(|id| live_ids.contains(id));

        // 3. 检测从上一帧离开活跃快照的退出候选。
        let mut departed: Vec<NodeId> = self
            .live_exit_records
            .keys()
            .copied()
            .filter(|id| !live_ids.contains(id))
            .collect();
        departed.sort_unstable();

        for id in departed {
            let Some(record) = self.live_exit_records.remove(&id) else {
                continue;
            };
            let hidden_by_ancestor = layout.is_in_display_none_subtree(id)
                || record
                    .ancestors
                    .iter()
                    .any(|&ancestor| layout.is_in_display_none_subtree(ancestor));
            if !animations_enabled || hidden_by_ancestor {
                engine.remove_node(MotionKey::Element(id));
                self.exited.push(id);
                continue;
            }
            let exit_elem = inject_exit_attrs(&record.element);
            let exit_snapshot = PresentationSnapshot::new(
                vec![SnapshotNode::Element(exit_elem)],
                None,
                snapshot.appearance(),
                Vec::new(),
                snapshot.revision(),
            );
            let mut subtree_keys = Vec::new();
            collect_subtree_motion_keys(&exit_snapshot, &mut subtree_keys);

            // 干跑检查是否存在至少一条有限退出动画（无限循环子动画绝不触发或阻塞退出等待）。
            if !dry_run_ghost_has_finite_exit(&exit_snapshot, env, cascade_env, engine) {
                for &k in &subtree_keys {
                    engine.remove_node(k);
                }
                self.exited.push(id);
                continue;
            }

            self.exiting_ghosts.push(ExitingPresenceGhost {
                root_id: id,
                exit_snapshot,
                subtree_keys,
                parent_id: record.parent_id,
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
                aborted.push((ghost.root_id, ghost.subtree_keys.clone()));
                false
            } else {
                true
            }
        });
        for (id, keys) in aborted {
            for k in keys {
                engine.remove_node(k);
            }
            self.exited.push(id);
        }
    }

    /// 帧末保留活跃的退出 Presence 节点不可变快照与场景坐标，供后续卸载期活体布局退出使用。
    pub(super) fn retain_live_records(
        &mut self,
        scene: &Scene,
        layout: &RetainedLayout,
        snapshot: &PresentationSnapshot,
    ) {
        self.live_exit_records.clear();
        if !layout.cascade.is_active() {
            return;
        }
        for element in snapshot.elements() {
            if !layout.cascade.has_exit_presence(element.key()) {
                continue;
            }
            let id = element.id();
            let Some(scene_el) = scene.node(id) else {
                continue;
            };
            let parent_id = scene_el.parent();
            let parent_size = parent_id
                .and_then(|pid| scene.node(pid))
                .map_or((scene.viewport().width(), scene.viewport().height()), |p| {
                    (p.content_rect().width, p.content_rect().height)
                });
            let ancestors = layout.logical_ancestors(id);
            self.live_exit_records.insert(
                id,
                PresenceLiveRecord {
                    element: element.clone(),
                    parent_id,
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
            let Ok((mut mini_layout, _, _)) = RetainedLayout::full(
                &ghost.exit_snapshot,
                mini_vp,
                env,
                &empty_paths,
                &dummy_motion,
                shaper,
            ) else {
                for &k in &ghost.subtree_keys {
                    engine.remove_node(k);
                }
                self.exited.push(ghost.root_id);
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
                for &k in &ghost.subtree_keys {
                    engine.remove_node(k);
                }
                self.exited.push(ghost.root_id);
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
        Ok((active_roots, max_deadline))
    }
}

/// 复制退出节点子树，为根节点注入 `data-exiting=""` 与 `data-ending-style=""`
/// （移除任何陈旧 `data-starting-style` / `data-entering`；若原标签为 `overlay` 则映射为 `view`
/// 使其在独立幽灵微场景中按真实 Taffy 流式布局参与折叠动画）。
fn inject_exit_attrs(element: &SnapshotElement) -> SnapshotElement {
    let mut attrs: Vec<SnapshotAttr> = element
        .attrs()
        .iter()
        .filter(|a| {
            !matches!(
                a.name(),
                "data-starting-style"
                    | "data-entering"
                    | "data-exiting"
                    | "data-ending-style"
                    | "open"
            )
        })
        .cloned()
        .collect();
    attrs.push(SnapshotAttr::new(
        "data-exiting",
        SnapshotValue::Text(String::new()),
    ));
    attrs.push(SnapshotAttr::new(
        "data-ending-style",
        SnapshotValue::Text(String::new()),
    ));
    if element.tag() == "overlay" {
        attrs.push(SnapshotAttr::new("open", SnapshotValue::Bool(true)));
    }
    let children: Vec<SnapshotNode> = element.children().cloned().collect();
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

fn collect_subtree_motion_keys(snapshot: &PresentationSnapshot, out: &mut Vec<MotionKey>) {
    for el in snapshot.elements() {
        out.push(MotionKey::Element(el.id()));
        out.push(MotionKey::Pseudo(
            el.id(),
            super::pseudo::PseudoSlot::Before,
        ));
        out.push(MotionKey::Pseudo(el.id(), super::pseudo::PseudoSlot::After));
    }
}

fn dry_run_ghost_has_finite_exit(
    exit_snapshot: &PresentationSnapshot,
    env: &SceneEnv,
    cascade_env: &Environment,
    engine: &MotionEngine,
) -> bool {
    let empty_paths = InteractionPaths::default();
    let cascade = RetainedCascadeTree::build(exit_snapshot, env, &empty_paths, cascade_env);
    if !cascade.is_active() {
        return false;
    }
    let mut computed_by_key: HashMap<zenui_presentation::PresentationKey, Arc<ComputedStyle>> =
        HashMap::new();
    let mut walk_parent: HashMap<
        zenui_presentation::PresentationKey,
        zenui_presentation::PresentationKey,
    > = HashMap::new();
    for el in exit_snapshot.elements() {
        for child in el.children() {
            if let SnapshotNode::Element(ce) = child {
                walk_parent.insert(ce.key(), el.key());
            }
        }
    }
    for el in exit_snapshot.elements() {
        let Some(facts) = cascade.facts_for(el.key()) else {
            continue;
        };
        let parent_c = walk_parent
            .get(&el.key())
            .and_then(|pk| computed_by_key.get(pk))
            .map(Arc::as_ref);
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
