//! 保留场景的级联增量失效引擎（O(depth) 快照定位 + 对称差 + 依赖边 + 继承边剪枝）。
//!
//! 职责划分：
//! - 交互路径刷新（悬停/按下/焦点/拖放）：经 `NodeMeta.{logical_parent, child_index}` 与
//!   [`SnapshotElement::child`] 在 O(depth) 内定位受影响元素，不构建 `SnapshotIndex`，
//!   不遍历全树元素，不重建 `TreeIndex`；
//! - 确定性单遍自顶向下工作集：使用 `BTreeSet<(u32, CascadeNodeId)>` 按 `(depth, CascadeNodeId)`
//!   升序弹出，即使槽位回收破坏前序单调性也严格保证父节点恒先于子节点求值；
//! - 精确继承边剪枝：仅当 `Inherited::from_parent(&old_desc) != Inherited::from_parent(&new_desc)`
//!   或容器元数据变化时向全部直接子节点传播；当仅非继承属性变化时，只向显式读取过父级
//!   非继承属性（`read_parent_non_inherited`）的直接子节点传播。

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{
    NodeId, PresentationDelta, PresentationKey, PresentationSnapshot, SnapshotElement, SnapshotNode,
};
use zenui_style::ContainerType;
use zenui_style::cascade::{Environment, Inherited, MatchDepRecorder, NodeId as CascadeNodeId};

use crate::SceneError;
use crate::layout::geometry::Viewport;
use crate::layout::layout_error;
use crate::text::{TextContext, TextStyle};

use super::build::{Kind, element_layout};
use super::interaction::{InteractionPaths, SceneEnv};
use super::motion::Motion;
use super::retained::{NodeMeta, RetainedLayout, SnapshotIndex, invalidate};
use super::style::{Intrinsic, ResolvedStyle, SizeContext};

fn element_id(meta: &NodeMeta) -> Option<NodeId> {
    match meta.kind {
        Kind::Element(id) => Some(id),
        Kind::Pseudo(_, _) | Kind::Text => None,
    }
}

impl RetainedLayout {
    /// 经 `NodeMeta.{logical_parent, child_index}` 在 O(depth) 内定位快照中的元素，
    /// 避免每次交互刷新构建 O(N) 的 `SnapshotIndex`。
    pub(super) fn lookup_snapshot_element<'a>(
        &self,
        snapshot: &'a PresentationSnapshot,
        key: PresentationKey,
    ) -> Option<&'a SnapshotElement> {
        let mut indices: Vec<usize> = Vec::new();
        let mut cur_key = key;
        loop {
            let &tnode = self.nodes.get(&cur_key)?;
            let meta = self.meta.get(&tnode)?;
            indices.push(meta.child_index);
            match meta.logical_parent {
                Some(parent) => cur_key = parent,
                None => break,
            }
        }
        let root_idx = indices.pop()?;
        let mut node = snapshot.roots().get(root_idx)?;
        while let Some(child_idx) = indices.pop() {
            let SnapshotNode::Element(el) = node else {
                return None;
            };
            node = el.child(child_idx)?;
        }
        match node {
            SnapshotNode::Element(el) if el.key() == key => Some(el),
            _ => None,
        }
    }

    /// 经 `NodeMeta.logical_parent` 在 O(depth) 内定位快照中的任意节点（元素或文本）。
    pub(super) fn lookup_snapshot_node<'a>(
        &self,
        snapshot: &'a PresentationSnapshot,
        key: PresentationKey,
    ) -> Option<&'a SnapshotNode> {
        let mut indices: Vec<usize> = Vec::new();
        let mut cur_key = key;
        loop {
            let &tnode = self.nodes.get(&cur_key)?;
            let meta = self.meta.get(&tnode)?;
            indices.push(meta.child_index);
            match meta.logical_parent {
                Some(parent) => cur_key = parent,
                None => break,
            }
        }
        let root_idx = indices.pop()?;
        let mut node = snapshot.roots().get(root_idx)?;
        while let Some(child_idx) = indices.pop() {
            let SnapshotNode::Element(el) = node else {
                return None;
            };
            node = el.child(child_idx)?;
        }
        (node.key() == key).then_some(node)
    }

    /// O(depth) 计算元素的尺寸环境（视口 + 最近合格容器测量），零 `SnapshotIndex` 分配。
    pub(super) fn size_context_fast(
        &self,
        key: PresentationKey,
        viewport: Viewport,
    ) -> SizeContext {
        let mut context = SizeContext::viewport(viewport.width(), viewport.height());
        let mut width_resolved = false;
        let mut height_resolved = false;
        let mut current = self
            .nodes
            .get(&key)
            .and_then(|node| self.meta.get(node))
            .and_then(|meta| meta.logical_parent);
        while let Some(parent) = current {
            if let Some(&node) = self.nodes.get(&parent)
                && let Some(meta) = self.meta.get(&node)
            {
                let container = meta.resolved.and_then(ResolvedStyle::container);
                if !width_resolved && container.is_some() {
                    width_resolved = true;
                    context.container_width = element_id(meta)
                        .and_then(|id| self.measures.get(&id).map(|measure| measure.width));
                }
                if !height_resolved && container == Some(ContainerType::Size) {
                    height_resolved = true;
                    context.container_height = element_id(meta)
                        .and_then(|id| self.measures.get(&id).map(|measure| measure.height));
                }
                if width_resolved && height_resolved {
                    break;
                }
                current = meta.logical_parent;
            } else {
                break;
            }
        }
        context
    }

    /// 同一快照根下的增量级联刷新（零全树扫描、零 `SnapshotIndex`、零 `TreeIndex` 重建）。
    ///
    /// 返回本次实际调用样式解析的元素次数。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_cascade_incremental(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        cascade_env: &Environment,
        mut dirty: BTreeSet<CascadeNodeId>,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<u64, SceneError> {
        self.cascade
            .sync_interaction_incremental(snapshot, env, paths, cascade_env, &mut dirty);
        if dirty.is_empty() {
            return Ok(0);
        }
        self.run_cascade_dirty_worklist(
            snapshot,
            viewport,
            env,
            paths,
            motion,
            cascade_env,
            dirty,
            invalidated,
        )
    }

    /// 非拓扑 delta（无增删节点、无子序重排、无行带变化、无全局主题/外观变化）的增量级联应用路径。
    ///
    /// 返回 `Ok(None)` 表示检测到元素 intrinsic 变化需要全量重建；
    /// 否则返回 `Ok(Some(styles_resolved))`。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_apply_cascade_non_topology(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: &PresentationDelta,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        cascade_env: &Environment,
        mut dirty: BTreeSet<CascadeNodeId>,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<Option<u64>, SceneError> {
        let mut need_relation_rebuild = false;
        let mut candidates: Vec<PresentationKey> = delta
            .changed()
            .iter()
            .chain(delta.layout_roots())
            .copied()
            .collect();
        candidates.sort_unstable();
        candidates.dedup();

        let mut text_parents: Vec<PresentationKey> = Vec::new();
        for key in candidates {
            let Some(node) = self.lookup_snapshot_node(snapshot, key) else {
                return Ok(None);
            };
            match node {
                SnapshotNode::Element(element) => {
                    let Some(&tnode) = self.nodes.get(&key) else {
                        return Ok(None);
                    };
                    let intrinsic = Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                        SceneError::UnsupportedTag {
                            node: element.id(),
                            tag: element.tag(),
                        }
                    })?;
                    let Some(meta) = self.meta.get(&tnode) else {
                        return Ok(None);
                    };
                    if meta.intrinsic != Some(intrinsic) {
                        return Ok(None);
                    }
                    let deps_changed = self.cascade.sync_element_facts_incremental(
                        element,
                        snapshot,
                        env,
                        paths,
                        cascade_env,
                        &mut dirty,
                    );
                    need_relation_rebuild |= deps_changed;
                    if let Some(nid) = self.cascade.node_of_key(key) {
                        dirty.insert(nid);
                    }
                }
                SnapshotNode::Text(text) => {
                    let Some(&tnode) = self.nodes.get(&key) else {
                        return Ok(None);
                    };
                    let parent_key = self.meta.get(&tnode).and_then(|m| m.logical_parent);
                    let parent_meta = parent_key
                        .and_then(|pk| self.nodes.get(&pk))
                        .and_then(|pnode| self.meta.get(pnode));
                    let parent_style = parent_meta
                        .and_then(|m| m.resolved)
                        .map(ResolvedStyle::text_style)
                        .unwrap_or(TextStyle::DEFAULT);
                    let parent_target_style = parent_meta
                        .and_then(|m| m.target_resolved.or(m.resolved))
                        .map(ResolvedStyle::text_style)
                        .unwrap_or(TextStyle::DEFAULT);
                    let desired = TextContext::new(text.text().to_owned(), parent_style);
                    let desired_target =
                        TextContext::new(text.text().to_owned(), parent_target_style);
                    let current = self.tree.get_node_context(tnode);
                    let equal = current
                        .is_some_and(|ctx| ctx.text == desired.text && ctx.style == desired.style);
                    if !equal {
                        self.tree
                            .set_node_context(tnode, Some(desired.clone()))
                            .map_err(layout_error)?;
                        invalidate(&self.tree, self.root, tnode, invalidated);
                        self.target_layout_dirty = true;
                    }
                    if let Some(meta) = self.meta.get_mut(&tnode) {
                        if meta.target_text.as_ref() != Some(&desired_target) {
                            self.target_layout_dirty = true;
                        }
                        meta.text = Some(desired);
                        meta.target_text = Some(desired_target);
                    }
                    if let Some(pk) = parent_key {
                        text_parents.push(pk);
                    }
                }
            }
        }
        text_parents.sort_unstable();
        text_parents.dedup();
        for pk in text_parents {
            if let Some(parent_el) = self.lookup_snapshot_element(snapshot, pk) {
                let deps_changed = self.cascade.sync_element_facts_incremental(
                    parent_el,
                    snapshot,
                    env,
                    paths,
                    cascade_env,
                    &mut dirty,
                );
                need_relation_rebuild |= deps_changed;
                if let Some(nid) = self.cascade.node_of_key(pk) {
                    dirty.insert(nid);
                }
            }
        }
        if need_relation_rebuild {
            self.cascade.rebuild_relation_facts(snapshot, cascade_env);
        }
        self.cascade
            .sync_interaction_incremental(snapshot, env, paths, cascade_env, &mut dirty);
        let styles_resolved = self.run_cascade_dirty_worklist(
            snapshot,
            viewport,
            env,
            paths,
            motion,
            cascade_env,
            dirty,
            invalidated,
        )?;
        Ok(Some(styles_resolved))
    }

    /// 确定性自顶向下工作集求值循环：严格按 `(depth, CascadeNodeId)` 升序弹出，
    /// 即使存在空槽复用也保证父节点恒先于子节点，并按 `Inherited::from_parent` 与
    /// `read_parent_non_inherited` 精确剪枝后代传播。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_cascade_dirty_worklist(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        cascade_env: &Environment,
        dirty: BTreeSet<CascadeNodeId>,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<u64, SceneError> {
        let mut queue: BTreeSet<(u32, CascadeNodeId)> = dirty
            .into_iter()
            .map(|nid| (self.cascade.depth_of(nid), nid))
            .collect();
        let mut extra: BTreeSet<CascadeNodeId> = BTreeSet::new();
        let mut styles_resolved = 0u64;
        while let Some((_, nid)) = queue.pop_first() {
            let Some(key) = self.cascade.key_of(nid) else {
                continue;
            };
            let Some(element) = self.lookup_snapshot_element(snapshot, key) else {
                continue;
            };
            let Some(&tnode) = self.nodes.get(&key) else {
                continue;
            };
            let Some(meta) = self.meta.get(&tnode) else {
                continue;
            };
            let parent_key = meta.logical_parent;
            let old_text_style = meta.resolved.map(ResolvedStyle::text_style);
            let old_style = meta.style.clone();
            let old_order = meta.order;
            let old_target_style = meta.target_style.clone();
            let old_target_order = meta.target_order;
            let old_target_text_style = meta.target_resolved.map(ResolvedStyle::text_style);
            let old_target_containment = meta
                .target_resolved
                .map(ResolvedStyle::layout_containment_key);
            let old_target_text = meta.target_text.clone();
            let size = self.size_context_fast(key, viewport);
            let parent_computed = parent_key.and_then(|pk| self.cascade.computed(pk));

            let mut dep_recorder = MatchDepRecorder::new();
            let fresh = element_layout(
                snapshot,
                env,
                paths,
                element,
                size,
                &self.cascade,
                cascade_env,
                parent_computed,
                self.tree.calcs_mut(),
                Some(&mut dep_recorder),
            )?;
            styles_resolved += 1;
            self.last_style_dirty_nodes.push(tnode);
            if self.cascade.has_enter_presence(key) || self.cascade.has_exit_presence(key) {
                self.any_presence_nodes = true;
            }

            if let Some((style, read_parent_non_inherited)) = fresh.cascade_computed {
                let new_style = Arc::clone(&style);
                let (prev, container_meta_changed) = self.cascade.set_computed_cached(
                    key,
                    style,
                    read_parent_non_inherited,
                    Some(dep_recorder),
                    fresh.viewport_used,
                );
                if container_meta_changed {
                    self.size_conditions = true;
                    extra.clear();
                    self.cascade.push_structural_dependents(nid, &mut extra);
                    self.cascade.enqueue_subtree(nid, &mut extra);
                    for dep_nid in extra.iter().copied() {
                        queue.insert((self.cascade.depth_of(dep_nid), dep_nid));
                    }
                }
                let propagate_all_children = match &prev {
                    None => true,
                    Some(old) => {
                        Inherited::from_parent(&old.style) != Inherited::from_parent(&new_style)
                    }
                };
                if propagate_all_children {
                    for &child_nid in self.cascade.children_of(nid) {
                        queue.insert((self.cascade.depth_of(child_nid), child_nid));
                    }
                } else if let Some(old) = &prev
                    && old.style != new_style
                {
                    for &child_nid in self.cascade.children_of(nid) {
                        let child_reads_non_inherited = self
                            .cascade
                            .key_of(child_nid)
                            .and_then(|ck| self.cascade.cached(ck))
                            .is_none_or(|c| c.read_parent_non_inherited);
                        if child_reads_non_inherited {
                            queue.insert((self.cascade.depth_of(child_nid), child_nid));
                        }
                    }
                }
            }

            let new_style = fresh.style;
            let style_changed = old_style.as_ref() != Some(&new_style);
            let order_changed = old_order != fresh.order;
            let text_style_changed = old_text_style != Some(fresh.resolved.text_style());
            let target_layout_changed = old_target_style.as_ref() != Some(&new_style)
                || old_target_order != fresh.order
                || old_target_text_style != Some(fresh.resolved.text_style())
                || old_target_containment != Some(fresh.resolved.layout_containment_key())
                || old_target_text != fresh.display_text;
            if target_layout_changed {
                self.target_layout_dirty = true;
            }
            if style_changed {
                self.tree
                    .set_style(tnode, new_style.clone())
                    .map_err(layout_error)?;
                invalidate(&self.tree, self.root, tnode, invalidated);
            }
            if order_changed
                && self
                    .tree
                    .set_order(tnode, fresh.order)
                    .map_err(layout_error)?
                && let Some(parent) = self.tree.parent(tnode)
            {
                invalidate(&self.tree, self.root, parent, invalidated);
            }
            let _ = motion;
            if self
                .tree
                .set_layout_roles(
                    tnode,
                    fresh.resolved.establishes_fixed_cb(),
                    fresh.resolved.establishes_abs_cb(),
                    fresh.resolved.contain(),
                )
                .map_err(layout_error)?
            {
                invalidate(&self.tree, self.root, tnode, invalidated);
            }
            if let Some(desired) = fresh.display_text {
                let current = self.tree.get_node_context(tnode);
                let equal = current.is_some_and(|context| {
                    context.text == desired.text && context.style == desired.style
                });
                if !equal {
                    self.tree
                        .set_node_context(tnode, Some(desired.clone()))
                        .map_err(layout_error)?;
                    invalidate(&self.tree, self.root, tnode, invalidated);
                }
                if let Some(meta) = self.meta.get_mut(&tnode) {
                    meta.text = Some(desired.clone());
                    meta.target_text = Some(desired);
                }
            }
            if text_style_changed || old_target_text_style != Some(fresh.resolved.text_style()) {
                self.refresh_text_children(element, fresh.resolved, true, invalidated)?;
            }
            self.sync_pseudo_children(
                tnode,
                element.id(),
                fresh.pseudo_before,
                fresh.pseudo_after,
                size,
                invalidated,
            )?;
            if let Some(meta) = self.meta.get_mut(&tnode) {
                meta.style = Some(new_style.clone());
                meta.order = fresh.order;
                meta.resolved = Some(fresh.resolved);
                meta.cascade_transform = fresh.cascade_transform.clone();
                meta.paint_visuals = fresh.paint_visuals.clone();
                meta.computed = self.cascade.cached(key).map(|c| Arc::clone(&c.style));
                meta.target_style = Some(new_style);
                meta.pre_gutter_box = fresh.pre_gutter_box;
                meta.target_order = fresh.order;
                meta.target_resolved = Some(fresh.resolved);
                meta.target_cascade_transform = fresh.cascade_transform;
                meta.target_paint_visuals = fresh.paint_visuals;
                meta.written_explicit = fresh.written_explicit;
                meta.intrinsic_aspect_ratio = fresh.intrinsic_aspect_ratio;
                meta.owner_logical_align = fresh.owner_logical_align;
                meta.icon = fresh.icon;
                meta.image = fresh.image;
                meta.cursor = fresh.cursor;
                meta.cursor_control = fresh.cursor_control;
                meta.slide = fresh.slide;
                meta.hit_transparent = fresh.hit_transparent;
                meta.size_context = size;
            }
        }
        Ok(styles_resolved)
    }

    /// 按快照自顶向下刷新全部元素（零 `SnapshotIndex` 分配，递归下传 `parent_key`，
    /// 确保父级继承与关系选择器结果与全量构建严格一致）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_all_top_down(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        cascade_env: &Environment,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<u64, SceneError> {
        #[allow(clippy::too_many_arguments)]
        fn walk(
            retained: &mut RetainedLayout,
            node: &SnapshotNode,
            parent_key: Option<PresentationKey>,
            snapshot: &PresentationSnapshot,
            viewport: Viewport,
            env: &SceneEnv,
            paths: &InteractionPaths,
            motion: &Motion,
            cascade_env: &Environment,
            invalidated: &mut HashSet<TaffyNodeId>,
            styles_resolved: &mut u64,
        ) -> Result<(), SceneError> {
            let SnapshotNode::Element(element) = node else {
                return Ok(());
            };
            let key = element.key();
            let size = retained.size_context_fast(key, viewport);
            retained.refresh_element_with_parent(
                snapshot,
                element,
                parent_key,
                size,
                env,
                paths,
                motion,
                cascade_env,
                invalidated,
            )?;
            *styles_resolved += 1;
            for child in element.children() {
                walk(
                    retained,
                    child,
                    Some(key),
                    snapshot,
                    viewport,
                    env,
                    paths,
                    motion,
                    cascade_env,
                    invalidated,
                    styles_resolved,
                )?;
            }
            Ok(())
        }
        let mut styles_resolved = 0u64;
        self.cascade.prepare_top_down_refresh();
        for root in snapshot.roots() {
            walk(
                self,
                root,
                None,
                snapshot,
                viewport,
                env,
                paths,
                motion,
                cascade_env,
                invalidated,
                &mut styles_resolved,
            )?;
        }
        Ok(styles_resolved)
    }

    /// 浮层放置回填阶段的元素重解析：仅当目标样式/布局/绘制/伪元素真正发生变化时才覆写
    /// `meta.style` / `meta.resolved` / `meta.paint_visuals` / `meta.computed`，避免无变化时
    /// 覆盖 `pre_layout_motion` 已采样的在途过渡/Presence 中间态。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_overlay_feedback_element(
        &mut self,
        snapshot: &PresentationSnapshot,
        element: &SnapshotElement,
        size: SizeContext,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        index: &SnapshotIndex<'_>,
        cascade_env: &Environment,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let key = element.key();
        let Some(&node) = self.nodes.get(&key) else {
            return Ok(());
        };
        let Some(meta) = self.meta.get(&node) else {
            return Ok(());
        };
        if meta.intrinsic
            != Some(Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                SceneError::UnsupportedTag {
                    node: element.id(),
                    tag: element.tag(),
                }
            })?)
        {
            return Ok(());
        }
        let parent_computed = index.parent(key).and_then(|pk| self.cascade.computed(pk));
        let mut dep_recorder = self.cascade.is_active().then(MatchDepRecorder::new);
        let fresh = element_layout(
            snapshot,
            env,
            paths,
            element,
            size,
            &self.cascade,
            cascade_env,
            parent_computed,
            self.tree.calcs_mut(),
            dep_recorder.as_mut(),
        )?;
        if let Some((style, read_parent_non_inherited)) = fresh.cascade_computed {
            self.cascade.set_computed_cached(
                key,
                style,
                read_parent_non_inherited,
                dep_recorder,
                fresh.viewport_used,
            );
        }
        let target_unchanged = meta.target_style.as_ref() == Some(&fresh.style)
            && meta.target_order == fresh.order
            && meta.target_resolved == Some(fresh.resolved)
            && meta.target_cascade_transform == fresh.cascade_transform
            && meta.target_paint_visuals == fresh.paint_visuals
            && meta.target_text == fresh.display_text
            && meta.cursor == fresh.cursor
            && self.pseudo_box_matches(
                node,
                super::pseudo::PseudoSlot::Before,
                fresh.pseudo_before.as_ref(),
            )
            && self.pseudo_box_matches(
                node,
                super::pseudo::PseudoSlot::After,
                fresh.pseudo_after.as_ref(),
            );
        if target_unchanged {
            let is_animating = meta.style != meta.target_style
                || meta.resolved != meta.target_resolved
                || meta.cascade_transform != meta.target_cascade_transform
                || meta.paint_visuals != meta.target_paint_visuals;
            if !is_animating && let Some(meta) = self.meta.get_mut(&node) {
                meta.computed = self.cascade.cached(key).map(|c| Arc::clone(&c.style));
            }
            return Ok(());
        }
        // 目标样式确实因 `data-side`/`data-align`/`--anchor-*` 等发生变化：执行完整刷新。
        self.refresh_element(
            snapshot,
            element,
            size,
            env,
            paths,
            motion,
            index,
            cascade_env,
            invalidated,
        )
    }

    /// 重解析一个元素的样式；只有 Taffy 输入变化才失效几何。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_element(
        &mut self,
        snapshot: &PresentationSnapshot,
        element: &SnapshotElement,
        size: SizeContext,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        index: &SnapshotIndex<'_>,
        cascade_env: &Environment,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        self.refresh_element_with_parent(
            snapshot,
            element,
            index.parent(element.key()),
            size,
            env,
            paths,
            motion,
            cascade_env,
            invalidated,
        )
    }

    /// 零 `SnapshotIndex` 重解析单个元素（直接接收已解析的 `parent_key`）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_element_with_parent(
        &mut self,
        snapshot: &PresentationSnapshot,
        element: &SnapshotElement,
        parent_key: Option<PresentationKey>,
        size: SizeContext,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        cascade_env: &Environment,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let key = element.key();
        let Some(&node) = self.nodes.get(&key) else {
            return Ok(());
        };
        let Some(meta) = self.meta.get(&node) else {
            return Ok(());
        };
        if meta.intrinsic
            != Some(Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                SceneError::UnsupportedTag {
                    node: element.id(),
                    tag: element.tag(),
                }
            })?)
        {
            return Ok(());
        }
        let parent_computed = parent_key.and_then(|pk| self.cascade.computed(pk));
        let mut dep_recorder = self.cascade.is_active().then(MatchDepRecorder::new);
        let fresh = element_layout(
            snapshot,
            env,
            paths,
            element,
            size,
            &self.cascade,
            cascade_env,
            parent_computed,
            self.tree.calcs_mut(),
            dep_recorder.as_mut(),
        )?;
        if let Some((style, read_parent_non_inherited)) = fresh.cascade_computed {
            self.cascade.set_computed_cached(
                key,
                style,
                read_parent_non_inherited,
                dep_recorder,
                fresh.viewport_used,
            );
        }
        let old_text_style = meta.resolved.map(ResolvedStyle::text_style);
        let new_style = fresh.style;
        let style_changed = meta.style.as_ref() != Some(&new_style);
        let order_changed = meta.order != fresh.order;
        let text_style_changed = old_text_style != Some(fresh.resolved.text_style());
        let old_target_text_style = meta.target_resolved.map(ResolvedStyle::text_style);
        let target_layout_changed = meta.target_style.as_ref() != Some(&new_style)
            || meta.target_order != fresh.order
            || old_target_text_style != Some(fresh.resolved.text_style())
            || meta
                .target_resolved
                .map(ResolvedStyle::layout_containment_key)
                != Some(fresh.resolved.layout_containment_key())
            || meta.target_text != fresh.display_text;
        if target_layout_changed {
            self.target_layout_dirty = true;
        }
        if style_changed {
            self.tree
                .set_style(node, new_style.clone())
                .map_err(layout_error)?;
            invalidate(&self.tree, self.root, node, invalidated);
        }
        if order_changed
            && self
                .tree
                .set_order(node, fresh.order)
                .map_err(layout_error)?
            && let Some(parent) = self.tree.parent(node)
        {
            invalidate(&self.tree, self.root, parent, invalidated);
        }
        let _ = motion;
        if self
            .tree
            .set_layout_roles(
                node,
                fresh.resolved.establishes_fixed_cb(),
                fresh.resolved.establishes_abs_cb(),
                fresh.resolved.contain(),
            )
            .map_err(layout_error)?
        {
            invalidate(&self.tree, self.root, node, invalidated);
        }
        if let Some(desired) = fresh.display_text {
            let current = self.tree.get_node_context(node);
            let equal = current.is_some_and(|context| {
                context.text == desired.text && context.style == desired.style
            });
            if !equal {
                self.tree
                    .set_node_context(node, Some(desired.clone()))
                    .map_err(layout_error)?;
                invalidate(&self.tree, self.root, node, invalidated);
            }
            if let Some(meta) = self.meta.get_mut(&node) {
                meta.text = Some(desired.clone());
                meta.target_text = Some(desired);
            }
        }
        if text_style_changed
            || old_target_text_style != Some(fresh.resolved.text_style())
            || self.cascade.is_active()
        {
            self.refresh_text_children(element, fresh.resolved, true, invalidated)?;
        }
        self.sync_pseudo_children(
            node,
            element.id(),
            fresh.pseudo_before,
            fresh.pseudo_after,
            size,
            invalidated,
        )?;
        if let Some(meta) = self.meta.get_mut(&node) {
            meta.style = Some(new_style.clone());
            meta.order = fresh.order;
            meta.resolved = Some(fresh.resolved);
            meta.cascade_transform = fresh.cascade_transform.clone();
            meta.paint_visuals = fresh.paint_visuals.clone();
            meta.computed = self.cascade.cached(key).map(|c| Arc::clone(&c.style));
            meta.target_style = Some(new_style);
            meta.pre_gutter_box = fresh.pre_gutter_box;
            meta.target_order = fresh.order;
            meta.target_resolved = Some(fresh.resolved);
            meta.target_cascade_transform = fresh.cascade_transform;
            meta.target_paint_visuals = fresh.paint_visuals;
            meta.written_explicit = fresh.written_explicit;
            meta.intrinsic_aspect_ratio = fresh.intrinsic_aspect_ratio;
            meta.owner_logical_align = fresh.owner_logical_align;
            meta.logical_parent = parent_key;
            meta.icon = fresh.icon;
            meta.image = fresh.image;
            meta.cursor = fresh.cursor;
            meta.cursor_control = fresh.cursor_control;
            meta.slide = fresh.slide;
            meta.hit_transparent = fresh.hit_transparent;
            meta.size_context = size;
        }
        Ok(())
    }

    /// 父元素字号变化时，直接文本子节点的测量输入随之变化。
    ///
    /// `update_target == true` 时同时更新 `meta.target_text` 并在目标变化时标脏 L2 缓存；
    /// 动效帧叠加路径传入 `false`，保留 L2 目标文本输入不被动画中间字号污染。
    pub(super) fn refresh_text_children(
        &mut self,
        element: &SnapshotElement,
        resolved: ResolvedStyle,
        update_target: bool,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let style = resolved.text_style();
        for child in element.children() {
            let SnapshotNode::Text(text) = child else {
                continue;
            };
            let Some(&node) = self.nodes.get(&text.key()) else {
                continue;
            };
            let text_str = text.text();
            let tree_equal = self
                .tree
                .get_node_context(node)
                .is_some_and(|context| context.text == text_str && context.style == style);
            let meta_equal = self.meta.get(&node).is_some_and(|meta| {
                let text_ok = meta
                    .text
                    .as_ref()
                    .is_some_and(|c| c.text == text_str && c.style == style);
                let target_ok = !update_target
                    || meta
                        .target_text
                        .as_ref()
                        .is_some_and(|c| c.text == text_str && c.style == style);
                text_ok && target_ok
            });
            if tree_equal && meta_equal {
                continue;
            }
            let desired = TextContext::new(text_str.to_owned(), style);
            if !tree_equal {
                self.tree
                    .set_node_context(node, Some(desired.clone()))
                    .map_err(layout_error)?;
                invalidate(&self.tree, self.root, node, invalidated);
            }
            if let Some(meta) = self.meta.get_mut(&node) {
                meta.text = Some(desired.clone());
                if update_target && meta.target_text.as_ref() != Some(&desired) {
                    meta.target_text = Some(desired);
                    self.target_layout_dirty = true;
                }
            }
        }
        Ok(())
    }

    /// 检查给定 Taffy 节点在目标态是否声明了 `display: none`（供 L2 目标滚动测量使用）。
    pub(super) fn is_node_target_display_none(&self, node: TaffyNodeId) -> bool {
        self.meta.get(&node).is_some_and(|meta| {
            meta.target_style
                .as_ref()
                .or(meta.style.as_ref())
                .is_some_and(|s| s.display == taffy::prelude::Display::None)
        })
    }

    /// 检查给定 Taffy 节点是否声明了 `display: none`。
    pub(super) fn is_node_display_none(&self, node: TaffyNodeId) -> bool {
        self.meta.get(&node).is_some_and(|meta| {
            meta.style
                .as_ref()
                .is_some_and(|s| s.display == taffy::prelude::Display::None)
        })
    }

    /// 检查给定 Taffy 节点自身或其任意逻辑祖先（跨越脱离 Taffy 流的 `<overlay>` 根）是否声明了 `display: none`。
    pub(super) fn is_node_in_display_none_subtree(&self, mut node: TaffyNodeId) -> bool {
        loop {
            if node == self.root {
                return false;
            }
            if self.is_node_display_none(node) {
                return true;
            }
            let Some(parent_key) = self.meta.get(&node).and_then(|meta| meta.logical_parent) else {
                return false;
            };
            let Some(&parent_node) = self.nodes.get(&parent_key) else {
                return false;
            };
            node = parent_node;
        }
    }

    /// 检查给定元素自身或其任意逻辑祖先是否声明了 `display: none`。
    pub(super) fn is_in_display_none_subtree(&self, id: NodeId) -> bool {
        self.element_node(id)
            .is_some_and(|node| self.is_node_in_display_none_subtree(node))
    }

    /// 返回给定元素沿逻辑父链向上的全部祖先元素 ID（不含自身）。
    pub(super) fn logical_ancestors(&self, id: NodeId) -> Vec<NodeId> {
        let mut ancestors = Vec::new();
        let Some(mut node) = self.element_node(id) else {
            return ancestors;
        };
        while let Some(parent_key) = self.meta.get(&node).and_then(|meta| meta.logical_parent) {
            let Some(&parent_node) = self.nodes.get(&parent_key) else {
                break;
            };
            if parent_node == self.root {
                break;
            }
            if let Some(super::build::Kind::Element(parent_id)) =
                self.meta.get(&parent_node).map(|m| m.kind)
            {
                ancestors.push(parent_id);
            }
            node = parent_node;
        }
        ancestors
    }
}

impl super::SceneCache {
    /// 选择全量或保留路径，返回本次构建的布局计数。
    pub(super) fn build_layout(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) -> Result<super::LayoutStats, SceneError> {
        if let Some(state) = self.layout.as_mut()
            && state.text_scale == env.text_scale_percent()
            && state.direction == env.direction()
        {
            if state.snapshot.revision() == snapshot.revision() {
                if state.snapshot == *snapshot {
                    if state.calc_arena_oversized() {
                        state.compact_calc_arena();
                    }
                    if !state.calc_arena_hard_oversized() {
                        return match state.refresh(
                            snapshot,
                            viewport,
                            env,
                            paths,
                            &self.motion,
                            &mut self.shaper,
                        ) {
                            Ok((nodes, styles)) => {
                                Ok(super::LayoutStats::incremental(nodes, styles))
                            }
                            Err(err) => {
                                self.layout = None;
                                Err(err)
                            }
                        };
                    }
                }
                self.layout = None;
            } else if let Some(delta) = delta {
                match state.try_apply(
                    snapshot,
                    delta,
                    viewport,
                    env,
                    paths,
                    &self.motion,
                    &mut self.shaper,
                ) {
                    Ok(Some((nodes, styles))) => {
                        return Ok(super::LayoutStats::incremental(nodes, styles));
                    }
                    Ok(None) => {
                        self.layout = None;
                    }
                    Err(err) => {
                        self.layout = None;
                        return Err(err);
                    }
                }
            }
        }
        let (state, nodes, styles) = RetainedLayout::full(
            snapshot,
            viewport,
            env,
            paths,
            &self.motion,
            &mut self.shaper,
        )?;
        self.layout = Some(state);
        Ok(super::LayoutStats::full(nodes, styles))
    }

    #[cfg(test)]
    pub(super) fn cascade_tree_arc(
        &self,
    ) -> Option<std::sync::Arc<zenui_style::cascade::ElementTree>> {
        self.layout.as_ref().map(|state| state.cascade.tree_arc())
    }
}
