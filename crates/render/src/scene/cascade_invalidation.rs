//! 保留场景的级联增量失效引擎（O(depth) 快照定位 + 对称差 + 依赖边 + 继承边剪枝）。
//!
//! 职责划分：
//! - 交互路径刷新（悬停/按下/焦点/拖放）：经 `NodeMeta.{logical_parent, child_index}` 与
//!   [`SnapshotElement::child`] 在 O(depth) 内定位受影响元素，不构建 `SnapshotIndex`，
//!   不遍历全树元素，不重建 `TreeIndex`；
//! - 确定性单遍自顶向下工作集：使用 `BTreeSet<CascadeNodeId>` 按前序下标升序弹出，
//!   保证父节点恒先于子节点求值；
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
use super::motion::{CascadeTransform, Motion};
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
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<u64, SceneError> {
        let mut dirty: BTreeSet<CascadeNodeId> = BTreeSet::new();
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
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<Option<u64>, SceneError> {
        let mut dirty: BTreeSet<CascadeNodeId> = BTreeSet::new();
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
                    let parent_style = parent_key
                        .and_then(|pk| self.nodes.get(&pk))
                        .and_then(|pnode| self.meta.get(pnode))
                        .and_then(|m| m.resolved)
                        .map(ResolvedStyle::text_style)
                        .unwrap_or(TextStyle::DEFAULT);
                    let desired = TextContext::new(text.text().to_owned(), parent_style);
                    let current = self.tree.get_node_context(tnode);
                    let equal = current
                        .is_some_and(|ctx| ctx.text == desired.text && ctx.style == desired.style);
                    if !equal {
                        self.tree
                            .set_node_context(tnode, Some(desired.clone()))
                            .map_err(layout_error)?;
                        invalidate(&self.tree, self.root, tnode, invalidated);
                    }
                    if let Some(meta) = self.meta.get_mut(&tnode) {
                        meta.text = Some(desired);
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

    /// 确定性前序单遍工作集求值循环：严格按 `CascadeNodeId` 升序弹出，确保父节点先于子节点，
    /// 并按 `Inherited::from_parent` 与 `read_parent_non_inherited` 精确剪枝后代传播。
    #[allow(clippy::too_many_arguments)]
    fn run_cascade_dirty_worklist(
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
        let mut styles_resolved = 0u64;
        while let Some(nid) = dirty.pop_first() {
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

            if let Some((primary, descendant, read_parent_non_inherited)) = fresh.cascade_computed {
                let new_desc = Arc::clone(&descendant);
                let (prev, container_meta_changed) = self.cascade.set_computed_cached(
                    key,
                    primary,
                    descendant,
                    read_parent_non_inherited,
                    Some(dep_recorder),
                );
                if container_meta_changed {
                    self.size_conditions = true;
                    self.cascade.push_structural_dependents(nid, &mut dirty);
                    self.cascade.enqueue_subtree(nid, &mut dirty);
                }
                let propagate_all_children = match &prev {
                    None => true,
                    Some(old) => {
                        Inherited::from_parent(&old.descendant) != Inherited::from_parent(&new_desc)
                    }
                };
                if propagate_all_children {
                    for &child_nid in self.cascade.children_of(nid) {
                        dirty.insert(child_nid);
                    }
                } else if let Some(old) = &prev
                    && old.descendant != new_desc
                {
                    for &child_nid in self.cascade.children_of(nid) {
                        let child_reads_non_inherited = self
                            .cascade
                            .key_of(child_nid)
                            .and_then(|ck| self.cascade.cached(ck))
                            .is_none_or(|c| c.read_parent_non_inherited);
                        if child_reads_non_inherited {
                            dirty.insert(child_nid);
                        }
                    }
                }
            }

            let new_style = fresh.style;
            let style_changed = old_style.as_ref() != Some(&new_style);
            let order_changed = old_order != fresh.order;
            let text_style_changed = old_text_style != Some(fresh.resolved.text_style());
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
            self.sync_element_fixed_cb(
                tnode,
                element.id(),
                fresh.resolved,
                fresh.cascade_transform.as_ref(),
                motion,
                env,
                invalidated,
            )?;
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
                    meta.text = Some(desired);
                }
            }
            if text_style_changed {
                self.refresh_text_children(element, fresh.resolved, invalidated)?;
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
                meta.style = Some(new_style);
                meta.order = fresh.order;
                meta.resolved = Some(fresh.resolved);
                meta.cascade_transform = fresh.cascade_transform;
                meta.paint_visuals = fresh.paint_visuals;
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

    /// 按快照自顶向下刷新全部元素（确保父级继承与关系选择器结果与全量构建严格一致）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_all_top_down(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        index: &SnapshotIndex<'_>,
        cascade_env: &Environment,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<u64, SceneError> {
        #[allow(clippy::too_many_arguments)]
        fn walk(
            retained: &mut RetainedLayout,
            node: &SnapshotNode,
            snapshot: &PresentationSnapshot,
            viewport: Viewport,
            env: &SceneEnv,
            paths: &InteractionPaths,
            motion: &Motion,
            index: &SnapshotIndex<'_>,
            cascade_env: &Environment,
            invalidated: &mut HashSet<TaffyNodeId>,
            styles_resolved: &mut u64,
        ) -> Result<(), SceneError> {
            let SnapshotNode::Element(element) = node else {
                return Ok(());
            };
            let size = retained.size_context_for(index, element.key(), viewport);
            retained.refresh_element(
                snapshot,
                element,
                size,
                env,
                paths,
                motion,
                index,
                cascade_env,
                invalidated,
            )?;
            *styles_resolved += 1;
            for child in element.children() {
                walk(
                    retained,
                    child,
                    snapshot,
                    viewport,
                    env,
                    paths,
                    motion,
                    index,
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
                snapshot,
                viewport,
                env,
                paths,
                motion,
                index,
                cascade_env,
                invalidated,
                &mut styles_resolved,
            )?;
        }
        Ok(styles_resolved)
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
        if let Some((primary, descendant, read_parent_non_inherited)) = fresh.cascade_computed {
            self.cascade.set_computed_cached(
                key,
                primary,
                descendant,
                read_parent_non_inherited,
                dep_recorder,
            );
        }
        let old_text_style = meta.resolved.map(ResolvedStyle::text_style);
        let new_style = fresh.style;
        let style_changed = meta.style.as_ref() != Some(&new_style);
        let order_changed = meta.order != fresh.order;
        let text_style_changed = old_text_style != Some(fresh.resolved.text_style());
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
        self.sync_element_fixed_cb(
            node,
            element.id(),
            fresh.resolved,
            fresh.cascade_transform.as_ref(),
            motion,
            env,
            invalidated,
        )?;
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
                meta.text = Some(desired);
            }
        }
        if text_style_changed || self.cascade.is_active() {
            self.refresh_text_children(element, fresh.resolved, invalidated)?;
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
            meta.style = Some(new_style);
            meta.order = fresh.order;
            meta.resolved = Some(fresh.resolved);
            meta.cascade_transform = fresh.cascade_transform;
            meta.paint_visuals = fresh.paint_visuals;
            meta.logical_parent = index.parent(key);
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
    pub(super) fn refresh_text_children(
        &mut self,
        element: &SnapshotElement,
        resolved: ResolvedStyle,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        for child in element.children() {
            let SnapshotNode::Text(text) = child else {
                continue;
            };
            let Some(&node) = self.nodes.get(&text.key()) else {
                continue;
            };
            let desired = TextContext::new(text.text().to_owned(), resolved.text_style());
            let current = self.tree.get_node_context(node);
            let equal = current.is_some_and(|context| {
                context.text == desired.text && context.style == desired.style
            });
            if equal {
                continue;
            }
            self.tree
                .set_node_context(node, Some(desired.clone()))
                .map_err(layout_error)?;
            invalidate(&self.tree, self.root, node, invalidated);
            if let Some(meta) = self.meta.get_mut(&node) {
                meta.text = Some(desired);
            }
        }
        Ok(())
    }

    /// 单源同步元素的 `position: fixed` 包含块标记：综合静态声明变换与运行中的变换过渡。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn sync_element_fixed_cb(
        &mut self,
        tnode: TaffyNodeId,
        id: NodeId,
        resolved: ResolvedStyle,
        cascade_transform: Option<&CascadeTransform>,
        motion: &Motion,
        env: &SceneEnv,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let from_motion = !resolved.has_declared_transform()
            && motion.has_active_transform_transition(id, resolved, cascade_transform, env);
        let desired = resolved.has_declared_transform() || from_motion;
        if from_motion {
            self.motion_fixed_cbs.insert(tnode);
        } else {
            self.motion_fixed_cbs.remove(&tnode);
        }
        if self
            .tree
            .set_establishes_fixed_cb(tnode, desired)
            .map_err(layout_error)?
        {
            invalidate(&self.tree, self.root, tnode, invalidated);
        }
        Ok(())
    }

    /// 在样式未变化或仅时钟推进帧同步受变换过渡维持的 `position: fixed` 包含块；
    /// 过渡落稳后自动释放包含块并仅对该子树触发一次重排。
    pub(super) fn sync_motion_fixed_cbs(
        &mut self,
        motion: &Motion,
        env: &SceneEnv,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        if self.motion_fixed_cbs.is_empty() && !motion.has_tracks() {
            return Ok(());
        }
        let mut candidates: Vec<TaffyNodeId> = self.motion_fixed_cbs.iter().copied().collect();
        for id in motion.track_node_ids() {
            if let Some(tnode) = self.element_node(id)
                && !self.motion_fixed_cbs.contains(&tnode)
            {
                candidates.push(tnode);
            }
        }
        for tnode in candidates {
            let Some(meta) = self.meta.get(&tnode) else {
                self.motion_fixed_cbs.remove(&tnode);
                continue;
            };
            let (Kind::Element(id), Some(resolved)) = (meta.kind, meta.resolved) else {
                self.motion_fixed_cbs.remove(&tnode);
                continue;
            };
            let cascade_transform = meta.cascade_transform.clone();
            self.sync_element_fixed_cb(
                tnode,
                id,
                resolved,
                cascade_transform.as_ref(),
                motion,
                env,
                invalidated,
            )?;
        }
        Ok(())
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
            && state.viewport == viewport
            && state.text_scale == env.text_scale_percent()
            && state.direction == env.direction()
        {
            if state.snapshot.revision() == snapshot.revision() {
                if state.snapshot == *snapshot && !state.calc_arena_oversized() {
                    return match state.refresh(
                        snapshot,
                        viewport,
                        env,
                        paths,
                        &self.motion,
                        &mut self.shaper,
                    ) {
                        Ok((nodes, styles)) => Ok(super::LayoutStats::incremental(nodes, styles)),
                        Err(err) => {
                            self.layout = None;
                            Err(err)
                        }
                    };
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
