//! 尺寸条件的第二次布局：测量声明容器、重解析条件样式并校验固定点。
//!
//! 视口尺寸条件在第一次布局就按 [`Viewport`] 解析；container 条件需要先有
//! 容器内容盒，因此第一次布局把它们当作不成立。测量后，带 container 条件的
//! 元素按最近合格容器重新解析；Taffy 输入真正变化时只重排失效子树。第二次
//! 布局结束后用同一组测量再解析一遍：若结果与已应用样式不同，说明条件依赖
//! 它自己控制的尺寸，场景返回显式循环错误，而不是继续迭代或静默震荡。
//!
//! 条件只改变样式与几何，不改变 Node ID、快照或业务状态；resize 只是新的
//! viewport 输入，保留布局增量更新合成根并按实际容器尺寸变化重解析受影响条件。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{
    NodeId, PresentationKey, PresentationSnapshot, SnapshotElement, SnapshotNode,
};
use zenui_style::ContainerType;
use zenui_style::cascade::{
    CascadePseudoElement, CompiledSheet, ComputedStyle, Environment, MatchDepRecorder,
    PseudoElementMask, ViewportUseFlags,
};

use crate::SceneError;
use crate::layout::geometry::Viewport;
use crate::layout::layout_error;
use crate::text::TextShaper;

use super::build::{Kind, element_layout, is_overlay_element};
use super::interaction::{InteractionPaths, SceneEnv};
use super::motion::Motion;
use super::pseudo::PseudoSlot;
use super::retained::{NodeMeta, RetainedLayout, SnapshotIndex, compute_layout};
use super::style::{ResolvedStyle, SizeContext};

/// 一个声明容器的内容盒测量；container 条件读取这两个值。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ContainerMeasure {
    pub(super) width: f32,
    pub(super) height: f32,
}

/// 固定点校验通过后待原子写回的收敛元数据。
struct VerifiedCondition {
    key: PresentationKey,
    node: TaffyNodeId,
    size_context: SizeContext,
    cascade_computed: Option<(Arc<ComputedStyle>, bool)>,
    dep_recorder: Option<MatchDepRecorder>,
    viewport_used: ViewportUseFlags,
}

/// 解析一个元素的尺寸环境：当前视口 + 最近合格容器的测量。
///
/// 宽度条件查询最近的 `container` 或 `container-size` 祖先；高度条件只查询
/// 最近的 `container-size` 祖先。第一个合格祖先即使尚未测量也终止该轴的
/// 查找：未测量表示条件不成立，而不是跳到一个更远的容器。
pub(super) fn size_context(
    nodes: &HashMap<PresentationKey, TaffyNodeId>,
    meta: &HashMap<TaffyNodeId, NodeMeta>,
    index: &SnapshotIndex<'_>,
    key: PresentationKey,
    viewport: Viewport,
    measures: &HashMap<NodeId, ContainerMeasure>,
) -> SizeContext {
    let mut context = SizeContext::viewport(viewport.width(), viewport.height());
    let mut width_resolved = false;
    let mut height_resolved = false;
    let mut current = index.parent(key);
    while let Some(parent) = current {
        if let Some(&node) = nodes.get(&parent)
            && let Some(meta) = meta.get(&node)
        {
            let container = meta.resolved.and_then(ResolvedStyle::container);
            if !width_resolved && container.is_some() {
                width_resolved = true;
                context.container_width =
                    element_id(meta).and_then(|id| measures.get(&id).map(|measure| measure.width));
            }
            if !height_resolved && container == Some(ContainerType::Size) {
                height_resolved = true;
                context.container_height =
                    element_id(meta).and_then(|id| measures.get(&id).map(|measure| measure.height));
            }
        }
        if width_resolved && height_resolved {
            break;
        }
        current = index.parent(parent);
    }
    context
}

fn element_id(meta: &NodeMeta) -> Option<NodeId> {
    match meta.kind {
        Kind::Element(id) => Some(id),
        Kind::Pseudo(_, _) | Kind::Text => None,
    }
}

impl RetainedLayout {
    /// 元素自身样式表或从祖先传播的后代工具类表是否含实际命中当前元素的级联 `@container` 查询。
    ///
    /// 先以 O(1) 表级静态标记快速剪枝，再对候选元素单次取树内 `Facts`，复用与求值一致的
    /// 非容器条件（`@media`/`@supports`/`@starting-style`）与真实选择器匹配路径。
    fn element_has_cascade_container_query(
        &self,
        element: &SnapshotElement,
        cascade_env: &Environment,
    ) -> bool {
        let own_has_cq = element.style_set().has_container_queries();
        let (comps, utils) = if self.cascade.is_active() {
            (
                self.cascade.ancestor_components(element.key()),
                self.cascade.ancestor_utilities(element.key()),
            )
        } else {
            (&[][..], &[][..])
        };
        let ancestor_has_cq = comps.iter().chain(utils.iter()).any(|s| {
            s.sheet()
                .try_compiled_ref()
                .ok()
                .flatten()
                .is_some_and(CompiledSheet::has_descendant_container_queries)
        });
        if !own_has_cq && !ancestor_has_cq {
            return false;
        }
        let Some(facts) = self.cascade.facts_for(element.key()) else {
            return own_has_cq;
        };
        let matches_for = |target: &zenui_style::cascade::Facts| {
            (own_has_cq
                && element
                    .style_set()
                    .matches_container_query(target, cascade_env))
                || (ancestor_has_cq
                    && comps.iter().chain(utils.iter()).any(|s| {
                        s.sheet()
                            .try_compiled_ref()
                            .ok()
                            .flatten()
                            .is_some_and(|c| {
                                c.matches_descendant_container_query(target, cascade_env)
                            })
                    }))
        };
        if matches_for(&facts) {
            return true;
        }
        let mask = self.cascade.pseudo_mask(element.key());
        if mask.is_empty() {
            return false;
        }
        for (flag, pe) in [
            (PseudoElementMask::BEFORE, CascadePseudoElement::Before),
            (PseudoElementMask::AFTER, CascadePseudoElement::After),
            (
                PseudoElementMask::PLACEHOLDER,
                CascadePseudoElement::Placeholder,
            ),
            (
                PseudoElementMask::SELECTION,
                CascadePseudoElement::Selection,
            ),
        ] {
            if mask.contains(flag) && matches_for(&facts.clone().with_pseudo_element(Some(pe))) {
                return true;
            }
        }
        false
    }

    /// 元素自身声明或经祖先工具类传播是否受 container 尺寸条件影响。
    fn element_has_effective_container_condition(
        &self,
        element: &SnapshotElement,
        cascade_env: &Environment,
    ) -> bool {
        self.element_has_cascade_container_query(element, cascade_env)
    }

    /// 收集快照中所有位于 `<overlay>` 子树内（含 `<overlay>` 根本身）的元素 key。
    ///
    /// 页面两阶段布局跳过这些元素：每个 `<overlay>` 在放置阶段完成自身几何测量后，
    /// 再经 [`Self::resolve_overlay_size_conditions`] 独立执行容器查询解析与固定点校验。
    fn collect_overlay_subtree_keys(snapshot: &PresentationSnapshot) -> HashSet<PresentationKey> {
        fn walk(node: &SnapshotNode, inside: bool, out: &mut HashSet<PresentationKey>) {
            let SnapshotNode::Element(element) = node else {
                return;
            };
            let now_inside = inside || is_overlay_element(element);
            if now_inside {
                out.insert(element.key());
            }
            for child in element.children() {
                walk(child, now_inside, out);
            }
        }
        let mut keys = HashSet::new();
        for root in snapshot.roots() {
            walk(root, false, &mut keys);
        }
        keys
    }

    /// 收集当前 `<overlay>` 单元所属的元素（包含根与非嵌套 `<overlay>` 后代）。
    fn collect_single_overlay_elements(overlay_root: &SnapshotElement) -> Vec<&SnapshotElement> {
        fn walk<'a>(
            element: &'a SnapshotElement,
            is_root: bool,
            out: &mut Vec<&'a SnapshotElement>,
        ) {
            if !is_root && is_overlay_element(element) {
                return;
            }
            out.push(element);
            for child in element.children() {
                if let SnapshotNode::Element(child_el) = child {
                    walk(child_el, false, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(overlay_root, true, &mut out);
        out
    }

    /// 解析页面流中的 container 尺寸条件并做有界的第二次布局。
    ///
    /// `<overlay>` 子树中的 container 条件留待每个浮层放置完成后由
    /// [`Self::resolve_overlay_size_conditions`] 独立解析与固定点校验。
    /// 返回本次因条件变化而失效的 `(布局节点数, 样式解析次数)`。
    pub(super) fn resolve_size_conditions(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
    ) -> Result<(u64, u64), SceneError> {
        if !self.size_conditions {
            return Ok((0, 0));
        }
        let cascade_active = self.cascade.is_active();
        let cascade_env = if cascade_active {
            self.cascade_env_for(snapshot, viewport, env)
        } else {
            Environment::default()
        };
        let overlay_keys = Self::collect_overlay_subtree_keys(snapshot);
        let index = SnapshotIndex::new(snapshot);
        let measured = self.measure_containers(snapshot, &overlay_keys)?;
        let cascade_measures_changed = if cascade_active {
            self.cascade.apply_container_measures(&measured)
        } else {
            false
        };
        let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
        let mut styles_resolved = 0u64;
        let mut changed = false;
        let mut cascade_refreshed: HashSet<PresentationKey> = HashSet::new();
        let measures_changed = self.measures != measured;
        for element in snapshot.elements() {
            if overlay_keys.contains(&element.key()) {
                continue;
            }
            let cascade_cq = self.element_has_cascade_container_query(element, &cascade_env);
            let ancestor_refreshed = cascade_active
                && index
                    .parent(element.key())
                    .is_some_and(|pk| cascade_refreshed.contains(&pk));
            if !cascade_cq && !ancestor_refreshed {
                continue;
            }
            let context = size_context(
                &self.nodes,
                &self.meta,
                &index,
                element.key(),
                viewport,
                &measured,
            );
            let Some(&node) = self.nodes.get(&element.key()) else {
                continue;
            };
            let Some(applied) = self.meta.get(&node).map(|meta| meta.size_context) else {
                continue;
            };
            let container_dims_equal = applied.container_width == context.container_width
                && applied.container_height == context.container_height;
            if !ancestor_refreshed
                && container_dims_equal
                && !(cascade_cq && (measures_changed || cascade_measures_changed))
            {
                if let Some(meta) = self.meta.get_mut(&node) {
                    meta.size_context = context;
                }
                continue;
            }
            self.refresh_element(
                snapshot,
                element,
                context,
                env,
                paths,
                motion,
                &index,
                &cascade_env,
                &mut invalidated,
            )?;
            styles_resolved += 1;
            if cascade_active {
                cascade_refreshed.insert(element.key());
            }
            changed = true;
        }
        if !invalidated.is_empty() {
            compute_layout(&mut self.tree, self.root, viewport, shaper)?;
        }
        if changed {
            self.last_layout_was_full = true;
            // 第二次布局后重新测量；条件若依赖它自己控制的尺寸，激活集合会
            // 再次改变，这里显式拒绝，不进入无界迭代。
            let settled = self.measure_containers(snapshot, &overlay_keys)?;
            if cascade_active {
                self.cascade.apply_container_measures(&settled);
            }
            let mut verified = Vec::new();
            for element in snapshot.elements() {
                if overlay_keys.contains(&element.key()) {
                    continue;
                }
                if !self.element_has_effective_container_condition(element, &cascade_env)
                    && !cascade_refreshed.contains(&element.key())
                {
                    continue;
                }
                let context = size_context(
                    &self.nodes,
                    &self.meta,
                    &index,
                    element.key(),
                    viewport,
                    &settled,
                );
                if let Some(update) = self.verify_condition(
                    snapshot,
                    element,
                    context,
                    env,
                    paths,
                    &index,
                    &cascade_env,
                )? {
                    verified.push(update);
                }
                styles_resolved += 1;
            }
            // 全部固定点校验通过后再原子写回收敛容器尺寸下的依赖元数据与 `SizeContext`，
            // 避免初始值碰巧相同却从字面值切到 `inherit` 或激活新结构规则时残留旧依赖边。
            for update in verified {
                if let Some((style, read_parent_non_inherited)) = update.cascade_computed {
                    self.cascade.set_computed_cached(
                        update.key,
                        style,
                        read_parent_non_inherited,
                        update.dep_recorder,
                        update.viewport_used,
                    );
                }
                if let Some(meta) = self.meta.get_mut(&update.node) {
                    meta.size_context = update.size_context;
                }
            }
            self.measures = settled;
        } else {
            self.measures = measured;
        }
        Ok((invalidated.len() as u64, styles_resolved))
    }

    /// 在单个 `<overlay>` 完成首次放置后，解析其子树内的 `@container` 查询并做固定点校验。
    ///
    /// 返回是否因容器条件变化触发了子树重排。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_overlay_size_conditions(
        &mut self,
        snapshot: &PresentationSnapshot,
        overlay_root: &SnapshotElement,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
        mut relayout_overlay: impl FnMut(&mut Self, &mut TextShaper) -> Result<(), SceneError>,
    ) -> Result<bool, SceneError> {
        if !self.size_conditions {
            return Ok(false);
        }
        let cascade_active = self.cascade.is_active();
        let cascade_env = if cascade_active {
            self.cascade_env_for(snapshot, viewport, env)
        } else {
            Environment::default()
        };
        let subtree_elements = Self::collect_single_overlay_elements(overlay_root);
        let any_cq = subtree_elements
            .iter()
            .any(|el| self.element_has_effective_container_condition(el, &cascade_env));
        if !any_cq {
            return Ok(false);
        }
        let index = SnapshotIndex::new(snapshot);
        let mut measured = self.measures.clone();
        self.measure_elements_into(&subtree_elements, &mut measured)?;
        let cascade_measures_changed = if cascade_active {
            self.cascade.apply_container_measures(&measured)
        } else {
            false
        };
        let measures_changed = self.measures != measured;
        let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
        let mut changed = false;
        let mut cascade_refreshed: HashSet<PresentationKey> = HashSet::new();
        for &element in &subtree_elements {
            let cascade_cq = self.element_has_cascade_container_query(element, &cascade_env);
            let ancestor_refreshed = cascade_active
                && index
                    .parent(element.key())
                    .is_some_and(|pk| cascade_refreshed.contains(&pk));
            if !cascade_cq && !ancestor_refreshed {
                continue;
            }
            let context = size_context(
                &self.nodes,
                &self.meta,
                &index,
                element.key(),
                viewport,
                &measured,
            );
            let Some(&node) = self.nodes.get(&element.key()) else {
                continue;
            };
            let Some(applied) = self.meta.get(&node).map(|meta| meta.size_context) else {
                continue;
            };
            let container_dims_equal = applied.container_width == context.container_width
                && applied.container_height == context.container_height;
            if !ancestor_refreshed
                && container_dims_equal
                && !(cascade_cq && (measures_changed || cascade_measures_changed))
            {
                if let Some(meta) = self.meta.get_mut(&node) {
                    meta.size_context = context;
                }
                continue;
            }
            self.refresh_element(
                snapshot,
                element,
                context,
                env,
                paths,
                motion,
                &index,
                &cascade_env,
                &mut invalidated,
            )?;
            if cascade_active {
                cascade_refreshed.insert(element.key());
            }
            changed = true;
        }
        let did_relayout = !invalidated.is_empty();
        if did_relayout {
            relayout_overlay(self, shaper)?;
        }
        if changed {
            let mut settled = self.measures.clone();
            self.measure_elements_into(&subtree_elements, &mut settled)?;
            if cascade_active {
                self.cascade.apply_container_measures(&settled);
            }
            let mut verified = Vec::new();
            for &element in &subtree_elements {
                if !self.element_has_effective_container_condition(element, &cascade_env)
                    && !cascade_refreshed.contains(&element.key())
                {
                    continue;
                }
                let context = size_context(
                    &self.nodes,
                    &self.meta,
                    &index,
                    element.key(),
                    viewport,
                    &settled,
                );
                if let Some(update) = self.verify_condition(
                    snapshot,
                    element,
                    context,
                    env,
                    paths,
                    &index,
                    &cascade_env,
                )? {
                    verified.push(update);
                }
            }
            for update in verified {
                if let Some((style, read_parent_non_inherited)) = update.cascade_computed {
                    self.cascade.set_computed_cached(
                        update.key,
                        style,
                        read_parent_non_inherited,
                        update.dep_recorder,
                        update.viewport_used,
                    );
                }
                if let Some(meta) = self.meta.get_mut(&update.node) {
                    meta.size_context = update.size_context;
                }
            }
            self.measures = settled;
        } else {
            self.measures = measured;
        }
        Ok(did_relayout)
    }

    /// 第二次布局后的固定点校验；结果变化即条件循环。
    #[allow(clippy::too_many_arguments)]
    fn verify_condition(
        &mut self,
        snapshot: &PresentationSnapshot,
        element: &SnapshotElement,
        context: SizeContext,
        env: &SceneEnv,
        paths: &InteractionPaths,
        index: &SnapshotIndex<'_>,
        cascade_env: &Environment,
    ) -> Result<Option<VerifiedCondition>, SceneError> {
        let Some(&node) = self.nodes.get(&element.key()) else {
            return Ok(None);
        };
        let Some(meta) = self.meta.get(&node) else {
            return Ok(None);
        };
        let parent_computed = index
            .parent(element.key())
            .and_then(|pk| self.cascade.computed(pk));
        let mut dep_recorder = self.cascade.is_active().then(MatchDepRecorder::new);
        let fresh = element_layout(
            snapshot,
            env,
            paths,
            element,
            context,
            &self.cascade,
            cascade_env,
            parent_computed,
            self.tree.calcs_mut(),
            dep_recorder.as_mut(),
        )?;
        let stable = meta.target_style.as_ref() == Some(&fresh.style)
            && meta.target_order == fresh.order
            && meta.target_resolved == Some(fresh.resolved)
            && meta.target_cascade_transform == fresh.cascade_transform
            && meta.target_paint_visuals == fresh.paint_visuals
            && meta.cursor == fresh.cursor
            && self.pseudo_box_matches(node, PseudoSlot::Before, fresh.pseudo_before.as_ref())
            && self.pseudo_box_matches(node, PseudoSlot::After, fresh.pseudo_after.as_ref())
            && (!self.cascade.is_active()
                || match (
                    self.cascade.cached(element.key()),
                    fresh.cascade_computed.as_ref(),
                ) {
                    (Some(prev), Some((style, _))) => prev.style.as_ref() == style.as_ref(),
                    (None, None) => true,
                    _ => false,
                });
        if stable {
            return Ok(Some(VerifiedCondition {
                key: element.key(),
                node,
                size_context: context,
                cascade_computed: fresh.cascade_computed,
                dep_recorder,
                viewport_used: fresh.viewport_used,
            }));
        }
        let container = nearest_container(&self.nodes, &self.meta, index, element.key());
        // 上一次构建的状态不再是可信的固定点；下一次构建必须重新验算，
        // 即使快照与环境都没有变化。
        self.measures.clear();
        self.cascade.clear_container_measures();
        Err(SceneError::SizeConditionCycle {
            node: element.id(),
            container,
        })
    }

    /// 测量全部页面声明容器的内容盒，按 Node ID 索引（跳过 `<overlay>` 子树）。
    fn measure_containers(
        &self,
        snapshot: &PresentationSnapshot,
        skip_keys: &HashSet<PresentationKey>,
    ) -> Result<HashMap<NodeId, ContainerMeasure>, SceneError> {
        let elements: Vec<&SnapshotElement> = snapshot
            .elements()
            .filter(|element| !skip_keys.contains(&element.key()))
            .collect();
        let mut measures = HashMap::new();
        self.measure_elements_into(&elements, &mut measures)?;
        Ok(measures)
    }

    fn measure_elements_into(
        &self,
        elements: &[&SnapshotElement],
        measures: &mut HashMap<NodeId, ContainerMeasure>,
    ) -> Result<(), SceneError> {
        for &element in elements {
            let Some(&node) = self.nodes.get(&element.key()) else {
                continue;
            };
            let Some(meta) = self.meta.get(&node) else {
                continue;
            };
            if meta.resolved.and_then(ResolvedStyle::container).is_none()
                || self.is_node_in_display_none_subtree(node)
            {
                continue;
            }
            let layout = self.tree.layout(node).map_err(layout_error)?;
            let width = (layout.size.width
                - layout.border.left
                - layout.border.right
                - layout.padding.left
                - layout.padding.right)
                .max(0.0);
            let height = (layout.size.height
                - layout.border.top
                - layout.border.bottom
                - layout.padding.top
                - layout.padding.bottom)
                .max(0.0);
            measures.insert(element.id(), ContainerMeasure { width, height });
        }
        Ok(())
    }
}

/// 循环错误里报告最近的声明容器；没有容器时返回 `None`。
fn nearest_container(
    nodes: &HashMap<PresentationKey, TaffyNodeId>,
    meta: &HashMap<TaffyNodeId, NodeMeta>,
    index: &SnapshotIndex<'_>,
    key: PresentationKey,
) -> Option<NodeId> {
    let mut current = index.parent(key);
    while let Some(parent) = current {
        if let Some(&node) = nodes.get(&parent)
            && let Some(meta) = meta.get(&node)
            && meta.resolved.and_then(ResolvedStyle::container).is_some()
        {
            return element_id(meta);
        }
        current = index.parent(parent);
    }
    None
}
