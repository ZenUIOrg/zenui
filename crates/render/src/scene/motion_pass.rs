//! S06 预布局统一动效遍（`Resolve -> Animate -> Target Layout Cache (L2) -> Layout`）。
//!
//! 位于 `SceneCache::build_scene` 中 `resolve_size_conditions` 之后、`emit` 之前：
//! 1. 按快照前序（父严格先于子）求值所有活跃元素与 `::before`/`::after` 伪元素的计算值动效；
//! 2. O(1) 门控执行 `@starting-style` / `[data-starting-style]` / `[data-entering]` 原子入场求值；
//! 3. 将插值后的 [`ComputedStyle`] 经 `cascade_bridge::overlay_animated_computed_style` 单源投影回
//!    Taffy `Style` / `ResolvedStyle` / `CascadeTransform` / `PaintVisuals`；
//! 4. 维护 L2 目标布局缓存（无布局动画时 O(0) 开销；有布局动画时仅在目标输入变化首帧求解并缓存 `target_layout_rects`，
//!    后续时钟推进帧直接复用缓存供焦点显露与 overlay 锚点放置，而当前帧 Taffy 几何驱动命中/caret/IME/UIA）。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::Style;
use zenui_presentation::{
    NodeId, PresentationKey, PresentationSnapshot, SnapshotElement, SnapshotNode,
};
use zenui_style::cascade::animate::{
    AnimCategoryFlags, AnimatableProp, all_animatable_standard_props, property_differs,
};
use zenui_style::cascade::{
    ComputedStyle, DisplayVal, Environment, KeyframesDef, StandardProperty, WrittenProperties,
};

use crate::SceneError;
use crate::layout::geometry::{Rect, Viewport};
use crate::layout::layout_error;
use crate::text::{TextContext, TextShaper};

use super::cascade_bridge::overlay_animated_computed_style;
use super::cascade_bridge_conv::apply_effective_contain_and_overflow;
use super::display_text;
use super::interaction::SceneEnv;
use super::motion::{CascadeTransform, Motion};
use super::motion_engine::{MotionEngine, MotionKey, NodeMotionInput};
use super::paint_visuals::PaintVisuals;
use super::pseudo::{PseudoSlot, effective_input_text_style, refresh_animated_inline_pseudos};
use super::retained::{
    RetainedLayout, TargetLayoutBox, compute_layout_with_ghost_bounds, invalidate,
};
use super::style::{Intrinsic, ResolvedStyle};
use super::style_interp::physical_text_align;

/// 将动效采样态中建立 `position: fixed` 包含块的属性标志同步到 `ResolvedStyle`。
fn apply_fixed_cb_flags(anim_computed: &ComputedStyle, resolved: &mut ResolvedStyle) {
    if anim_computed
        .effects
        .as_deref()
        .and_then(|e| e.transform_ops.as_deref())
        .is_some_and(|ops| !ops.is_empty())
        || anim_computed
            .effects
            .as_deref()
            .is_some_and(|e| e.translate.is_some() || e.scale.is_some() || e.rotate.is_some())
    {
        resolved.has_declared_transform = true;
    }
    if anim_computed
        .effects
        .as_deref()
        .and_then(|e| e.filter_ops.as_deref())
        .is_some_and(|ops| !ops.is_empty())
    {
        resolved.has_declared_filter = true;
    }
    if anim_computed
        .effects
        .as_deref()
        .and_then(|e| e.backdrop_filter_ops.as_deref())
        .is_some_and(|ops| !ops.is_empty())
    {
        resolved.has_declared_backdrop_filter = true;
    }
}

/// 预布局动效遍汇总（驱动 `Scene::is_animating`、`frame_delay`、退出幽灵存活、合成器离载与 S07 增量发射脏集）。
#[derive(Clone, Debug, Default)]
pub(super) struct PreLayoutMotionSummary {
    pub(super) has_running_finite: bool,
    pub(super) has_running_infinite: bool,
    pub(super) has_unoffloadable_infinite: bool,
    pub(super) finite_deadline_ms: Option<f64>,
    /// 本帧满足线性无限旋转时间线前提的候选节点事实（在发射后交由 `compositor` 校验几何/遮挡/裁剪）。
    pub(super) compositor_spins: Vec<super::compositor::CompositorSpinFact>,
    /// 本次动效遍实际修改了绘制/布局输出的 Taffy 节点集合（供 S07 增量发射纳入脏集）。
    pub(super) motion_updated_nodes: Vec<TaffyNodeId>,
    /// 本次是否走了 O(K) 增量动效快路径（无拓扑卸载，结束时跳过 `last_seen` 全表裁剪）。
    pub(super) incremental: bool,
}

impl PreLayoutMotionSummary {
    fn merge(
        &mut self,
        finite: bool,
        infinite: bool,
        unoffloadable_infinite: bool,
        deadline: Option<f64>,
        compositor_spin: Option<super::compositor::CompositorSpinFact>,
    ) {
        self.has_running_finite |= finite;
        self.has_running_infinite |= infinite;
        self.has_unoffloadable_infinite |= unoffloadable_infinite;
        if let Some(spin) = compositor_spin {
            self.compositor_spins.push(spin);
        }
        if let Some(d) = deadline {
            self.finite_deadline_ms = Some(self.finite_deadline_ms.map_or(d, |cur| cur.max(d)));
        }
    }
}

/// 单个节点在本次预布局遍计算出的当前帧有效输入。
struct PendingNodeUpdate {
    tnode: TaffyNodeId,
    element_id: NodeId,
    style: Style,
    order: i32,
    computed: Arc<ComputedStyle>,
    resolved: ResolvedStyle,
    cascade_transform: Option<CascadeTransform>,
    paint_visuals: Option<Arc<PaintVisuals>>,
    text_ctx: Option<TextContext>,
    layout_roles: (bool, bool, zenui_style::cascade::ContainFlags),
}

/// 判定动效期间的包含块/隔离标志变化是否会影响任何节点的布局几何。
///
/// `establishes_fixed_cb` / `establishes_abs_cb` 仅影响定位后代与树根的 ICB 归属；
/// 无 Taffy 子节点的非根叶节点（例如旋转中的 `<icon class="animate-spin">`）不引起布局变化。
fn layout_roles_affect_layout(
    tree: &crate::layout::calc_tree::CalcTaffyTree<TextContext>,
    tnode: TaffyNodeId,
    new_roles: (bool, bool, zenui_style::cascade::ContainFlags),
    target_roles: (bool, bool, zenui_style::cascade::ContainFlags),
) -> bool {
    if new_roles.2 != target_roles.2 {
        return true;
    }
    if new_roles == target_roles {
        return false;
    }
    tree.parent(tnode).is_none() || tree.children_slice(tnode).map_or(true, |c| !c.is_empty())
}

/// 主场景构建的预布局统一动效遍（含 Presence 帧初同步与 L2 目标布局缓存）。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_pre_layout_motion(
    layout: &mut RetainedLayout,
    motion: &mut Motion,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    layout_recomputed: bool,
    shaper: &mut TextShaper,
) -> Result<PreLayoutMotionSummary, SceneError> {
    let now_ms = motion.ticker().now_millis_f64();
    let animations_enabled = !env.reduced_motion();
    let cascade_env = layout.cascade_env_for(snapshot, viewport, env);

    // O(K) 增量动效快路径：无拓扑/布局变更、无覆盖层、无 Presence、无布局动画且所有脏/活跃节点均纯绘制动效时，
    // 直接只评估受影响节点，彻底消除静态悬停与 60fps 颜色/不透明度过渡时的全树 O(N) 扫描。
    if !layout_recomputed
        && !layout.last_layout_was_full
        && !layout.keyframes_media_crossed
        && layout.overlays.is_empty()
        && !layout.any_presence_nodes
        && motion.presence.is_empty()
        && !layout.has_active_layout_animation
        && layout.target_layout_rects.is_empty()
        && layout.target_overlay_rects.is_empty()
        && motion.engine.has_seen_build()
        && let Some(summary) = try_run_motion_pass_incremental(
            layout,
            &mut motion.engine,
            snapshot,
            &cascade_env,
            now_ms,
            animations_enabled,
        )?
    {
        return Ok(summary);
    }

    // 帧初同步 Presence 退出状态（忽略关闭的 `<overlay>` 子树，使其与卸载共享同一 Presence 生命周期，
    // 并在评估活跃节点前处理中途重入平滑反转，保住 `MotionEngine` 轨道）。
    if layout.any_presence_nodes || !motion.presence.is_empty() {
        let live_ids = collect_live_presence_ids(snapshot);
        motion.engine.begin_frame();
        motion.presence.begin_frame(
            &live_ids,
            layout,
            &mut motion.engine,
            snapshot,
            env,
            &cascade_env,
            animations_enabled,
        )?;
    } else {
        motion.engine.begin_frame();
    }

    run_motion_pass_core(
        layout,
        &mut motion.engine,
        (layout.any_presence_nodes || !motion.presence.is_empty()).then_some(&mut motion.presence),
        snapshot,
        viewport,
        &cascade_env,
        now_ms,
        animations_enabled,
        shaper,
    )
}

/// `inert` 退出幽灵微场景专用的预布局动效遍（复用主 `MotionEngine`，不重复驱动 Presence）。
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_pre_layout_motion_for_ghost(
    layout: &mut RetainedLayout,
    engine: &mut MotionEngine,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    now_ms: f64,
    shaper: &mut TextShaper,
) -> Result<PreLayoutMotionSummary, SceneError> {
    let cascade_env = layout.cascade_env_for(snapshot, viewport, env);
    run_motion_pass_core(
        layout,
        engine,
        None,
        snapshot,
        viewport,
        &cascade_env,
        now_ms,
        true,
        shaper,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_motion_pass_core(
    layout: &mut RetainedLayout,
    engine: &mut MotionEngine,
    mut presence: Option<&mut super::motion_presence::MotionPresence>,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    cascade_env: &Environment,
    now_ms: f64,
    animations_enabled: bool,
    shaper: &mut TextShaper,
) -> Result<PreLayoutMotionSummary, SceneError> {
    let mut summary = PreLayoutMotionSummary::default();
    let mut animated_by_key: HashMap<PresentationKey, (Arc<ComputedStyle>, Arc<ComputedStyle>)> =
        HashMap::new();
    let mut updates: Vec<PendingNodeUpdate> = Vec::new();
    let mut pseudo_text_updates: Vec<(TaffyNodeId, TextContext)> = Vec::new();
    let mut text_refresh_elements: Vec<(TaffyNodeId, ResolvedStyle, PresentationKey)> = Vec::new();
    let mut layout_animated_nodes: HashSet<TaffyNodeId> = HashSet::new();
    let empty_kf: BTreeMap<String, KeyframesDef> = BTreeMap::new();

    // 按快照前序遍历，保证父节点 `(target, animated)` 严格先于子节点与伪元素就绪（跳过关闭的 `<overlay>` 子树）。
    let mut stack: Vec<(&SnapshotElement, Option<PresentationKey>)> = Vec::new();
    for root in snapshot.roots().iter().rev() {
        if let SnapshotNode::Element(el) = root
            && !is_closed_overlay(el)
        {
            stack.push((el, None));
        }
    }

    while let Some((el, parent_key)) = stack.pop() {
        let Some(&tnode) = layout.nodes.get(&el.key()) else {
            continue;
        };
        let Some((
            intrinsic_opt,
            target_display_none,
            target_pre_gutter,
            target_order,
            target_resolved,
            target_cursor,
            written_explicit,
            intrinsic_aspect_ratio,
            owner_logical_align,
            cur_order,
            cur_resolved_opt,
        )) = layout.meta.get(&tnode).and_then(|m| {
            let target_style = m.target_style.as_ref()?;
            let target_resolved = m.target_resolved?;
            Some((
                m.intrinsic,
                target_style.display == taffy::prelude::Display::None,
                m.pre_gutter_box,
                m.target_order,
                target_resolved,
                m.cursor,
                m.written_explicit,
                m.intrinsic_aspect_ratio,
                m.owner_logical_align,
                m.order,
                m.resolved,
            ))
        })
        else {
            continue;
        };

        let key = MotionKey::Element(el.id());
        let mut descend_children = !target_display_none;

        if layout.cascade.is_active()
            && let Some(cached) = layout.cascade.cached(el.key())
        {
            let base_target = Arc::clone(&cached.style);
            let parent_pair = parent_key.and_then(|pk| animated_by_key.get(&pk));
            let parent_target_ref = parent_pair.map(|(pt, _)| pt.as_ref());
            let parent_delta = parent_pair.map(|(pt, pa)| (pt.as_ref(), pa.as_ref()));
            let parent_dir = parent_target_ref.map_or(cascade_env.direction, |p| p.props.direction);

            // O(1) 门控原子入场（`@starting-style` / `[data-starting-style]` / `[data-entering]`），
            // 同时处理系统关闭动效直达稳态、退出中途重入平滑反转与单侧 Presence `<overlay>` 入场交付。
            let has_enter_presence =
                presence.is_some() && layout.cascade.has_enter_presence(el.key());
            let has_entering_dep =
                has_enter_presence && layout.cascade.has_entering_attr_dep(el.key());
            let rescued = presence
                .as_deref_mut()
                .is_some_and(|p| p.take_rescued_reentry(el.id()));
            let is_presence_overlay_newly_open = el.tag() == "overlay"
                && base_target.layout.display != DisplayVal::None
                && presence
                    .as_deref()
                    .is_some_and(|p| !p.was_live_presence_overlay(el.id()))
                && (has_enter_presence || layout.cascade.has_exit_presence(el.key()));
            let newly =
                has_enter_presence && engine.is_newly_styleable(key, base_target.layout.display);
            let was_entering = presence.as_deref().is_some_and(|p| p.is_entering(el.id()));

            let mut starting_before: Option<Arc<ComputedStyle>> = None;
            let mut eval_target = Arc::clone(&base_target);
            let mut entering_uses_keyframes = false;

            if animations_enabled {
                if newly && !rescued {
                    starting_before = layout.cascade.resolve_with_presence_override(
                        el.key(),
                        el,
                        parent_target_ref,
                        cascade_env,
                        true,
                        &[("data-starting-style", ""), ("data-entering", "")],
                    )?;
                    if has_entering_dep
                        && let Some(entering_style) =
                            layout.cascade.resolve_with_presence_override(
                                el.key(),
                                el,
                                parent_target_ref,
                                cascade_env,
                                false,
                                &[("data-entering", "")],
                            )?
                    {
                        let has_kf = entering_style
                            .effects
                            .as_deref()
                            .and_then(|e| e.motion.as_deref())
                            .is_some_and(|m| m.has_any_animation());
                        if has_kf {
                            eval_target = entering_style;
                            entering_uses_keyframes = true;
                        } else if starting_before.is_none() {
                            starting_before = Some(entering_style);
                        }
                    }
                } else if was_entering
                    && has_entering_dep
                    && let Some(entering_style) = layout.cascade.resolve_with_presence_override(
                        el.key(),
                        el,
                        parent_target_ref,
                        cascade_env,
                        false,
                        &[("data-entering", "")],
                    )?
                {
                    let has_kf = entering_style
                        .effects
                        .as_deref()
                        .and_then(|e| e.motion.as_deref())
                        .is_some_and(|m| m.has_any_animation());
                    if has_kf {
                        eval_target = entering_style;
                        entering_uses_keyframes = true;
                    }
                }
            }

            let needs_kf = eval_target
                .effects
                .as_deref()
                .and_then(|e| e.motion.as_deref())
                .is_some_and(|m| m.has_any_animation());
            let kf_map = if needs_kf {
                Some(layout.cascade.collect_active_keyframes(el, cascade_env))
            } else {
                None
            };

            let mut outcome = engine.evaluate_node(NodeMotionInput {
                key,
                target: &eval_target,
                starting_before: starting_before.as_ref(),
                parent_delta,
                written_explicit,
                keyframes: kf_map.as_deref().unwrap_or(&empty_kf),
                env: cascade_env,
                now_ms,
                animations_enabled,
            });

            if let Some(pres) = presence.as_deref_mut()
                && (has_enter_presence || rescued || was_entering || is_presence_overlay_newly_open)
            {
                if !animations_enabled {
                    if newly || rescued || was_entering || is_presence_overlay_newly_open {
                        pres.push_entered_immediate(el.id());
                    }
                } else if newly || rescued {
                    if outcome.has_running_finite {
                        pres.mark_entering(el.id());
                    } else {
                        pres.push_entered_immediate(el.id());
                    }
                } else if was_entering && !outcome.has_running_finite {
                    pres.complete_entering(el.id());
                    if entering_uses_keyframes && eval_target != base_target {
                        let base_needs_kf = base_target
                            .effects
                            .as_deref()
                            .and_then(|e| e.motion.as_deref())
                            .is_some_and(|m| m.has_any_animation());
                        let base_kf = if base_needs_kf && kf_map.is_none() {
                            Some(layout.cascade.collect_active_keyframes(el, cascade_env))
                        } else {
                            kf_map
                        };
                        outcome = engine.evaluate_node(NodeMotionInput {
                            key,
                            target: &base_target,
                            starting_before: None,
                            parent_delta,
                            written_explicit,
                            keyframes: if base_needs_kf {
                                base_kf.as_deref().unwrap_or(&empty_kf)
                            } else {
                                &empty_kf
                            },
                            env: cascade_env,
                            now_ms,
                            animations_enabled,
                        });
                    }
                } else if is_presence_overlay_newly_open {
                    pres.push_entered_immediate(el.id());
                }
            }

            summary.merge(
                outcome.has_running_finite,
                outcome.has_running_infinite,
                outcome.has_unoffloadable_infinite,
                outcome.finite_deadline_ms,
                outcome.compositor_spin,
            );
            let anim_computed = Arc::clone(&outcome.animated);
            super::cascade_bridge::verify_computed_style_capabilities(el.id(), &anim_computed)?;
            descend_children = anim_computed.layout.display != DisplayVal::None;
            animated_by_key.insert(
                el.key(),
                (Arc::clone(&base_target), Arc::clone(&anim_computed)),
            );

            let diff_from_target = anim_computed != base_target;
            if !diff_from_target {
                let mut new_resolved = target_resolved;
                if outcome
                    .categories
                    .contains(AnimCategoryFlags::AFFECTS_FIXED_CB)
                {
                    apply_fixed_cb_flags(&anim_computed, &mut new_resolved);
                }
                let layout_roles = new_resolved.layout_containment_key();
                let layout_differs = layout_roles_affect_layout(
                    &layout.tree,
                    tnode,
                    layout_roles,
                    target_resolved.layout_containment_key(),
                );
                if layout_differs {
                    layout_animated_nodes.insert(tnode);
                }
                let m = &layout.meta[&tnode];
                let cur_diff = m.style != m.target_style
                    || cur_order != target_order
                    || cur_resolved_opt != Some(new_resolved)
                    || m.cascade_transform != m.target_cascade_transform
                    || m.paint_visuals != m.target_paint_visuals;
                if cur_diff || layout_differs {
                    if cur_resolved_opt.map(ResolvedStyle::text_style)
                        != Some(new_resolved.text_style())
                    {
                        text_refresh_elements.push((tnode, new_resolved, el.key()));
                    }
                    let mut new_style = m
                        .target_style
                        .clone()
                        .expect("target_style checked before motion pass");
                    new_style.scrollbar_width = 0.0;
                    updates.push(PendingNodeUpdate {
                        tnode,
                        element_id: el.id(),
                        style: new_style,
                        order: target_order,
                        computed: Arc::clone(&anim_computed),
                        resolved: new_resolved,
                        cascade_transform: m.target_cascade_transform.clone(),
                        paint_visuals: m.target_paint_visuals.clone(),
                        text_ctx: m.target_text.clone(),
                        layout_roles,
                    });
                }
            } else {
                let m = &layout.meta[&tnode];
                let target_style_ref = m
                    .target_style
                    .as_ref()
                    .expect("target_style checked before motion pass");
                let diff_written = compute_diff_written(&base_target, &anim_computed);
                let mut new_style = target_style_ref.clone();
                // 还原应用 `scrollbar-gutter` 前的原始内边距与宽度，防止动效帧重复叠加或离散过渡残留槽宽。
                if let Some(pg) = target_pre_gutter {
                    pg.restore(&mut new_style);
                }
                let mut new_resolved = target_resolved;
                let mut cur = target_cursor;
                let (new_tr, mut new_pv, new_order) = overlay_animated_computed_style(
                    &anim_computed,
                    diff_written,
                    parent_dir,
                    intrinsic_aspect_ratio,
                    m.target_paint_visuals.as_deref(),
                    m.target_cascade_transform.as_ref(),
                    target_order,
                    layout.tree.calcs_mut(),
                    &mut new_style,
                    &mut new_resolved,
                    &mut cur,
                );
                let live_logical_align = if diff_written.contains(StandardProperty::TextAlign) {
                    new_resolved.text.align
                } else {
                    owner_logical_align
                };
                new_resolved.text.direction = new_resolved.direction();
                new_resolved.text.align =
                    physical_text_align(live_logical_align, new_resolved.direction());
                if let Some(intrinsic) = intrinsic_opt {
                    refresh_animated_inline_pseudos(
                        &layout.cascade,
                        cascade_env,
                        el,
                        intrinsic,
                        &anim_computed,
                        diff_written,
                        base_target.slots != anim_computed.slots,
                        new_resolved,
                        live_logical_align,
                        &mut new_pv,
                    )?;
                }
                apply_effective_contain_and_overflow(&mut new_style, new_resolved);
                let _ = super::scroll_snap::apply_scrollbar_gutter_to_taffy(
                    &mut new_style,
                    new_resolved,
                    new_pv.as_deref(),
                    layout.tree.calcs_mut(),
                );
                let new_text_ctx = (intrinsic_opt == Some(Intrinsic::TextInput)).then(|| {
                    let disp = display_text(el);
                    let ts = effective_input_text_style(
                        disp.placeholder,
                        new_resolved,
                        new_pv.as_deref(),
                    );
                    TextContext::new(disp.text, ts)
                });
                let base_layout_diff = new_style != *target_style_ref
                    || new_order != target_order
                    || new_resolved.text_style() != target_resolved.text_style()
                    || new_text_ctx != m.target_text;
                if outcome
                    .categories
                    .contains(AnimCategoryFlags::AFFECTS_FIXED_CB)
                {
                    apply_fixed_cb_flags(&anim_computed, &mut new_resolved);
                }
                let layout_roles = new_resolved.layout_containment_key();
                let layout_differs = base_layout_diff
                    || layout_roles_affect_layout(
                        &layout.tree,
                        tnode,
                        layout_roles,
                        target_resolved.layout_containment_key(),
                    );
                if layout_differs {
                    layout_animated_nodes.insert(tnode);
                }
                let cur_diff = m.style.as_ref() != Some(&new_style)
                    || cur_order != new_order
                    || cur_resolved_opt != Some(new_resolved)
                    || m.cascade_transform != new_tr
                    || m.paint_visuals != new_pv;
                if cur_diff || layout_differs {
                    if cur_resolved_opt.map(ResolvedStyle::text_style)
                        != Some(new_resolved.text_style())
                    {
                        text_refresh_elements.push((tnode, new_resolved, el.key()));
                    }
                    new_style.scrollbar_width = 0.0;
                    updates.push(PendingNodeUpdate {
                        tnode,
                        element_id: el.id(),
                        style: new_style,
                        order: new_order,
                        computed: Arc::clone(&anim_computed),
                        resolved: new_resolved,
                        cascade_transform: new_tr,
                        paint_visuals: new_pv,
                        text_ctx: new_text_ctx,
                        layout_roles,
                    });
                }
            }

            // 仅当源元素当前未处于 `display: none` 时同步评估 `::before` / `::after` 合成伪元素盒动效。
            if descend_children {
                for slot in [PseudoSlot::Before, PseudoSlot::After] {
                    let Some(entry) = layout.pseudo_nodes.get(&(tnode, slot)).cloned() else {
                        continue;
                    };
                    let pnode = entry.box_node;
                    let Some(p_info) = layout.meta.get(&pnode).and_then(|pm| {
                        Some((
                            pm.target_computed.clone()?,
                            pm.target_style.clone()?,
                            pm.pre_gutter_box,
                            pm.target_order,
                            pm.target_resolved?,
                            pm.target_cascade_transform.clone(),
                            pm.target_paint_visuals.clone(),
                            pm.written_explicit,
                            pm.owner_logical_align,
                            pm.style.clone(),
                            pm.order,
                            pm.resolved,
                            pm.cascade_transform.clone(),
                            pm.paint_visuals.clone(),
                        ))
                    }) else {
                        continue;
                    };
                    let (
                        p_target_c,
                        p_target_st,
                        p_target_pre_gutter,
                        p_target_ord,
                        p_target_res,
                        p_target_tr,
                        p_target_pv,
                        p_written_exp,
                        p_align,
                        p_cur_st,
                        p_cur_ord,
                        p_cur_res,
                        p_cur_tr,
                        p_cur_pv,
                    ) = p_info;
                    let p_needs_kf = p_target_c
                        .effects
                        .as_deref()
                        .and_then(|e| e.motion.as_deref())
                        .is_some_and(|m| m.has_any_animation());
                    let p_kf_map = if p_needs_kf {
                        Some(layout.cascade.collect_active_keyframes(el, cascade_env))
                    } else {
                        None
                    };
                    let p_out = engine.evaluate_node(NodeMotionInput {
                        key: MotionKey::Pseudo(el.id(), slot),
                        target: &p_target_c,
                        starting_before: None,
                        parent_delta: Some((base_target.as_ref(), anim_computed.as_ref())),
                        written_explicit: p_written_exp,
                        keyframes: p_kf_map.as_deref().unwrap_or(&empty_kf),
                        env: cascade_env,
                        now_ms,
                        animations_enabled,
                    });
                    summary.merge(
                        p_out.has_running_finite,
                        p_out.has_running_infinite,
                        p_out.has_unoffloadable_infinite,
                        p_out.finite_deadline_ms,
                        p_out.compositor_spin,
                    );
                    super::cascade_bridge::verify_computed_style_capabilities(
                        el.id(),
                        &p_out.animated,
                    )?;
                    let p_diff = p_out.animated != p_target_c;
                    let (p_st, p_ord, mut p_res, p_tr, p_pv, p_base_layout_diff) = if !p_diff {
                        (
                            p_target_st.clone(),
                            p_target_ord,
                            p_target_res,
                            p_target_tr.clone(),
                            p_target_pv.clone(),
                            false,
                        )
                    } else {
                        let dw = compute_diff_written(&p_target_c, &p_out.animated);
                        let mut st = p_target_st.clone();
                        if let Some(pg) = p_target_pre_gutter {
                            pg.restore(&mut st);
                        }
                        let mut res = p_target_res;
                        let mut cur = None;
                        let (tr, pv, ord) = overlay_animated_computed_style(
                            &p_out.animated,
                            dw,
                            base_target.props.direction,
                            None,
                            p_target_pv.as_deref(),
                            p_target_tr.as_ref(),
                            p_target_ord,
                            layout.tree.calcs_mut(),
                            &mut st,
                            &mut res,
                            &mut cur,
                        );
                        res.text.direction = res.direction();
                        if !dw.contains(StandardProperty::TextAlign) {
                            res.text.align = physical_text_align(p_align, res.direction());
                        } else {
                            res.text.align = physical_text_align(res.text.align, res.direction());
                        }
                        apply_effective_contain_and_overflow(&mut st, res);
                        let _ = super::scroll_snap::apply_scrollbar_gutter_to_taffy(
                            &mut st,
                            res,
                            pv.as_deref(),
                            layout.tree.calcs_mut(),
                        );
                        let ld = st != p_target_st
                            || ord != p_target_ord
                            || res.text_style() != p_target_res.text_style();
                        (st, ord, res, tr, pv, ld)
                    };
                    if p_out
                        .categories
                        .contains(AnimCategoryFlags::AFFECTS_FIXED_CB)
                        && let Some(fx) = p_out.animated.effects.as_deref()
                    {
                        if fx.transform_ops.as_deref().is_some_and(|o| !o.is_empty())
                            || fx.translate.is_some()
                            || fx.scale.is_some()
                            || fx.rotate.is_some()
                        {
                            p_res.has_declared_transform = true;
                        }
                        if fx.filter_ops.as_deref().is_some_and(|o| !o.is_empty()) {
                            p_res.has_declared_filter = true;
                        }
                        if fx
                            .backdrop_filter_ops
                            .as_deref()
                            .is_some_and(|o| !o.is_empty())
                        {
                            p_res.has_declared_backdrop_filter = true;
                        }
                    }
                    let p_layout_roles = p_res.layout_containment_key();
                    let p_layout_diff = p_base_layout_diff
                        || layout_roles_affect_layout(
                            &layout.tree,
                            pnode,
                            p_layout_roles,
                            p_target_res.layout_containment_key(),
                        );
                    if p_layout_diff {
                        layout_animated_nodes.insert(pnode);
                    }
                    if p_cur_st.as_ref() != Some(&p_st)
                        || p_cur_ord != p_ord
                        || p_cur_res != Some(p_res)
                        || p_cur_tr != p_tr
                        || p_cur_pv != p_pv
                    {
                        if let Some(text_node) = entry.text_node
                            && p_cur_res.map(ResolvedStyle::text_style) != Some(p_res.text_style())
                        {
                            pseudo_text_updates.push((
                                text_node,
                                TextContext::new(entry.text_content.clone(), p_res.text_style()),
                            ));
                        }
                        let p_updated_computed = if !p_diff {
                            Arc::clone(&p_target_c)
                        } else {
                            p_out.animated
                        };
                        updates.push(PendingNodeUpdate {
                            tnode: pnode,
                            element_id: el.id(),
                            style: p_st,
                            order: p_ord,
                            computed: p_updated_computed,
                            resolved: p_res,
                            cascade_transform: p_tr,
                            paint_visuals: p_pv,
                            text_ctx: None,
                            layout_roles: p_layout_roles,
                        });
                    }
                }
            }
        }
        // `display: none` 子树（非 `allow-discrete` 过渡保活）跳过后代评估，由 `finish_frame` 裁剪隐藏轨道并避免提前消费 `@starting-style`。
        if descend_children {
            let base = stack.len();
            for child in el.children() {
                if let SnapshotNode::Element(ce) = child
                    && !is_closed_overlay(ce)
                {
                    stack.push((ce, Some(el.key())));
                }
            }
            stack[base..].reverse();
        }
    }

    // Scheme L2 目标布局缓存：按子树隔离（页面根与独立浮层互不污染），仅在目标输入变脏或首次进入动画时求解一次。
    let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
    let mut restored_for_target: HashSet<TaffyNodeId> = HashSet::new();
    let any_layout_animated = !layout_animated_nodes.is_empty();
    if layout.target_layout_dirty {
        layout.clear_target_layout_cache();
        layout.target_layout_dirty = false;
    }
    if any_layout_animated {
        let page_nodes = collect_taffy_subtree(&layout.tree, layout.root);
        let page_layout_animated = page_nodes.iter().any(|n| layout_animated_nodes.contains(n));
        if page_layout_animated {
            if !layout.target_layout_rects.contains_key(&layout.root) {
                let mut target_inv = HashSet::new();
                for &tnode in &page_nodes {
                    let Some(meta) = layout.meta.get(&tnode) else {
                        continue;
                    };
                    if let Some(ref ts) = meta.target_style
                        && meta.style.as_ref() != Some(ts)
                    {
                        layout
                            .tree
                            .set_style(tnode, ts.clone())
                            .map_err(layout_error)?;
                        invalidate(&layout.tree, layout.root, tnode, &mut target_inv);
                        restored_for_target.insert(tnode);
                    }
                    if meta.order != meta.target_order
                        && layout
                            .tree
                            .set_order(tnode, meta.target_order)
                            .map_err(layout_error)?
                        && let Some(parent) = layout.tree.parent(tnode)
                    {
                        invalidate(&layout.tree, layout.root, parent, &mut target_inv);
                        restored_for_target.insert(tnode);
                    }
                    if let Some(ref tt) = meta.target_text
                        && meta.text.as_ref() != Some(tt)
                    {
                        layout
                            .tree
                            .set_node_context(tnode, Some(tt.clone()))
                            .map_err(layout_error)?;
                        invalidate(&layout.tree, layout.root, tnode, &mut target_inv);
                        restored_for_target.insert(tnode);
                    }
                    if let Some(tr) = meta.target_resolved {
                        let (fixed_cb, abs_cb, contain) = tr.layout_containment_key();
                        if layout
                            .tree
                            .set_layout_roles(tnode, fixed_cb, abs_cb, contain)
                            .map_err(layout_error)?
                        {
                            invalidate(&layout.tree, layout.root, tnode, &mut target_inv);
                            restored_for_target.insert(tnode);
                        }
                    }
                }
                if !target_inv.is_empty() {
                    compute_layout_with_ghost_bounds(
                        &mut layout.tree,
                        layout.root,
                        viewport,
                        layout.ghost_root_width,
                        layout.ghost_fixed_cb,
                        shaper,
                    )?;
                }
                snapshot_target_subtree(layout, &page_nodes)?;
            }
        } else if layout.target_layout_rects.contains_key(&layout.root) {
            clear_target_subtree(layout, &page_nodes);
        }
        layout.has_active_layout_animation = true;
    } else if layout.has_active_layout_animation
        || !layout.target_layout_rects.is_empty()
        || !layout.target_overlay_rects.is_empty()
    {
        layout.clear_target_layout_cache();
        layout.has_active_layout_animation = false;
    }

    // 应用当前帧有效样式到 Taffy 与 `NodeMeta`（仅对真正变化的节点触发 Taffy 标脏）。
    let mut updated_nodes: HashSet<TaffyNodeId> = HashSet::with_capacity(updates.len());
    for upd in updates {
        updated_nodes.insert(upd.tnode);
        let Some(meta) = layout.meta.get_mut(&upd.tnode) else {
            continue;
        };
        let was_restored = restored_for_target.contains(&upd.tnode);
        let style_changed = was_restored || meta.style.as_ref() != Some(&upd.style);
        let order_changed = was_restored || meta.order != upd.order;
        let text_changed = upd.text_ctx.is_some() && (was_restored || meta.text != upd.text_ctx);
        let _ = upd.element_id;

        if style_changed {
            layout
                .tree
                .set_style(upd.tnode, upd.style.clone())
                .map_err(layout_error)?;
            invalidate(&layout.tree, layout.root, upd.tnode, &mut invalidated);
            meta.style = Some(upd.style);
        }
        if order_changed {
            if layout
                .tree
                .set_order(upd.tnode, upd.order)
                .map_err(layout_error)?
                && let Some(parent) = layout.tree.parent(upd.tnode)
            {
                invalidate(&layout.tree, layout.root, parent, &mut invalidated);
            }
            meta.order = upd.order;
        }
        if text_changed && let Some(ctx) = upd.text_ctx {
            layout
                .tree
                .set_node_context(upd.tnode, Some(ctx.clone()))
                .map_err(layout_error)?;
            invalidate(&layout.tree, layout.root, upd.tnode, &mut invalidated);
            meta.text = Some(ctx);
        }
        let (fixed_cb, abs_cb, contain) = upd.layout_roles;
        if layout
            .tree
            .set_layout_roles(upd.tnode, fixed_cb, abs_cb, contain)
            .map_err(layout_error)?
        {
            invalidate(&layout.tree, layout.root, upd.tnode, &mut invalidated);
        }
        meta.computed = Some(upd.computed);
        meta.resolved = Some(upd.resolved);
        meta.cascade_transform = upd.cascade_transform;
        meta.paint_visuals = upd.paint_visuals;
    }

    for (text_node, new_ctx) in pseudo_text_updates {
        updated_nodes.insert(text_node);
        layout
            .tree
            .set_node_context(text_node, Some(new_ctx.clone()))
            .map_err(layout_error)?;
        if let Some(tm) = layout.meta.get_mut(&text_node) {
            tm.text = Some(new_ctx);
        }
        invalidate(&layout.tree, layout.root, text_node, &mut invalidated);
    }

    for (_, new_resolved, el_key) in text_refresh_elements {
        if let Some(el) = layout.lookup_snapshot_element(snapshot, el_key) {
            layout.refresh_text_children(el, new_resolved, false, &mut invalidated)?;
        }
    }

    // 还原仅为了 L2 目标布局求解而临时写回目标态、但本帧不在 `updates` 中的节点（如文本叶节点或静止动画节点）。
    for tnode in restored_for_target {
        if updated_nodes.contains(&tnode) {
            continue;
        }
        let Some(meta) = layout.meta.get(&tnode) else {
            continue;
        };
        if let Some(ref cur_style) = meta.style {
            layout
                .tree
                .set_style(tnode, cur_style.clone())
                .map_err(layout_error)?;
            invalidate(&layout.tree, layout.root, tnode, &mut invalidated);
        }
        if layout
            .tree
            .set_order(tnode, meta.order)
            .map_err(layout_error)?
            && let Some(parent) = layout.tree.parent(tnode)
        {
            invalidate(&layout.tree, layout.root, parent, &mut invalidated);
        }
        if let Some(cur_resolved) = meta.resolved {
            let (fixed_cb, abs_cb, contain) = cur_resolved.layout_containment_key();
            if layout
                .tree
                .set_layout_roles(tnode, fixed_cb, abs_cb, contain)
                .map_err(layout_error)?
            {
                invalidate(&layout.tree, layout.root, tnode, &mut invalidated);
            }
        }
        if let Some(ref cur_text) = meta.text {
            let equal = layout
                .tree
                .get_node_context(tnode)
                .is_some_and(|c| c.text == cur_text.text && c.style == cur_text.style);
            if !equal {
                layout
                    .tree
                    .set_node_context(tnode, Some(cur_text.clone()))
                    .map_err(layout_error)?;
                invalidate(&layout.tree, layout.root, tnode, &mut invalidated);
            }
        }
    }

    if !invalidated.is_empty() {
        compute_layout_with_ghost_bounds(
            &mut layout.tree,
            layout.root,
            viewport,
            layout.ghost_root_width,
            layout.ghost_fixed_cb,
            shaper,
        )?;
    }

    summary.motion_updated_nodes = updated_nodes.into_iter().collect();
    crate::sort_util::sort_taffy_nodes(&mut summary.motion_updated_nodes);
    Ok(summary)
}

/// 检查节点是否处于 `display: none` 或关闭 `<overlay>` 祖先下（沿逻辑父链 O(depth) 上溯）。
fn is_hidden_by_ancestor(
    layout: &RetainedLayout,
    snapshot: &PresentationSnapshot,
    tnode: TaffyNodeId,
) -> bool {
    let mut cur_parent = layout.meta.get(&tnode).and_then(|m| m.logical_parent);
    while let Some(pk) = cur_parent {
        let Some(&ptnode) = layout.nodes.get(&pk) else {
            return true;
        };
        if let Some(el) = layout.lookup_snapshot_element(snapshot, pk)
            && is_closed_overlay(el)
        {
            return true;
        }
        let Some(pmeta) = layout.meta.get(&ptnode) else {
            return true;
        };
        if pmeta
            .target_style
            .as_ref()
            .is_some_and(|s| s.display == taffy::prelude::Display::None)
            || pmeta
                .style
                .as_ref()
                .is_some_and(|s| s.display == taffy::prelude::Display::None)
        {
            return true;
        }
        cur_parent = pmeta.logical_parent;
    }
    false
}

/// 尝试执行 O(K) 预布局纯绘制增量动效遍；遇到任何布局/继承/伪元素/display 动效立即返回 `Ok(None)` 走全量遍。
fn try_run_motion_pass_incremental(
    layout: &mut RetainedLayout,
    engine: &mut MotionEngine,
    snapshot: &PresentationSnapshot,
    cascade_env: &Environment,
    now_ms: f64,
    animations_enabled: bool,
) -> Result<Option<PreLayoutMotionSummary>, SceneError> {
    let mut candidates: Vec<TaffyNodeId> =
        Vec::with_capacity(layout.last_style_dirty_nodes.len() + engine.active_keys().len());
    candidates.extend_from_slice(&layout.last_style_dirty_nodes);
    for &key in engine.active_keys() {
        let MotionKey::Element(id) = key else {
            return Ok(None);
        };
        let Some(tnode) = layout.element_node(id) else {
            return Ok(None);
        };
        candidates.push(tnode);
    }
    crate::sort_util::sort_taffy_nodes(&mut candidates);
    candidates.dedup();

    // 零脏节点且零活跃轨道：O(1) 直接返回空闲汇总。
    if candidates.is_empty() {
        engine.begin_frame();
        return Ok(Some(PreLayoutMotionSummary {
            incremental: true,
            ..PreLayoutMotionSummary::default()
        }));
    }

    // 第一遍：纯只读验证所有候选节点均安全可增量（验证阶段绝不修改 `engine` 状态）。
    let mut visible_candidates: Vec<(TaffyNodeId, PresentationKey, NodeId)> =
        Vec::with_capacity(candidates.len());
    for &tnode in &candidates {
        let Some(meta) = layout.meta.get(&tnode) else {
            continue;
        };
        let Some(key) = meta.snapshot_key else {
            continue;
        };
        let Some(el) = layout.lookup_snapshot_element(snapshot, key) else {
            return Ok(None);
        };
        if is_closed_overlay(el) || is_hidden_by_ancestor(layout, snapshot, tnode) {
            continue;
        }
        let (Some(target_style), Some(_target_resolved)) =
            (meta.target_style.as_ref(), meta.target_resolved)
        else {
            continue;
        };
        if target_style.display == taffy::prelude::Display::None
            || meta
                .style
                .as_ref()
                .is_some_and(|s| s.display == taffy::prelude::Display::None)
        {
            return Ok(None);
        }
        let mkey = MotionKey::Element(el.id());
        if layout.cascade.is_active() {
            let Some(cached) = layout.cascade.cached(key) else {
                return Ok(None);
            };
            let has_pseudos = layout
                .pseudo_nodes
                .contains_key(&(tnode, PseudoSlot::Before))
                || layout
                    .pseudo_nodes
                    .contains_key(&(tnode, PseudoSlot::After))
                || engine.contains_key(MotionKey::Pseudo(el.id(), PseudoSlot::Before))
                || engine.contains_key(MotionKey::Pseudo(el.id(), PseudoSlot::After));
            if has_pseudos {
                return Ok(None);
            }
            let has_children = !meta.child_keys.is_empty() || layout.tree.parent(tnode).is_none();
            if !engine.is_paint_only_incremental_safe(
                mkey,
                &cached.style,
                has_children,
                cascade_env,
                animations_enabled,
            ) {
                return Ok(None);
            }
        }
        visible_candidates.push((tnode, key, el.id()));
    }

    // 第二遍：全部候选验证通过，仅评估这 K 个节点。
    engine.begin_frame();
    let empty_kf: BTreeMap<String, KeyframesDef> = BTreeMap::new();
    let mut summary = PreLayoutMotionSummary {
        incremental: true,
        ..PreLayoutMotionSummary::default()
    };

    for (tnode, pk, id) in visible_candidates {
        if !layout.cascade.is_active() {
            continue;
        }
        let Some(base_target) = layout.cascade.cached(pk).map(|c| Arc::clone(&c.style)) else {
            continue;
        };
        let Some(meta) = layout.meta.get(&tnode) else {
            continue;
        };
        let Some(target_resolved) = meta.target_resolved else {
            continue;
        };
        let Some(target_style) = meta.target_style.clone() else {
            continue;
        };
        let target_order = meta.target_order;
        let target_tr = meta.target_cascade_transform.clone();
        let target_pv = meta.target_paint_visuals.clone();
        let written_explicit = meta.written_explicit;
        let owner_logical_align = meta.owner_logical_align;
        let intrinsic_opt = meta.intrinsic;
        let cur_resolved = meta.resolved;
        let cur_tr = meta.cascade_transform.clone();
        let cur_pv = meta.paint_visuals.clone();

        let needs_kf = base_target
            .effects
            .as_deref()
            .and_then(|e| e.motion.as_deref())
            .is_some_and(|m| m.has_any_animation());
        let kf_map = if needs_kf && let Some(el) = layout.lookup_snapshot_element(snapshot, pk) {
            Some(layout.cascade.collect_active_keyframes(el, cascade_env))
        } else {
            None
        };

        let outcome = engine.evaluate_node(NodeMotionInput {
            key: MotionKey::Element(id),
            target: &base_target,
            starting_before: None,
            parent_delta: None,
            written_explicit,
            keyframes: kf_map.as_deref().unwrap_or(&empty_kf),
            env: cascade_env,
            now_ms,
            animations_enabled,
        });
        summary.merge(
            outcome.has_running_finite,
            outcome.has_running_infinite,
            outcome.has_unoffloadable_infinite,
            outcome.finite_deadline_ms,
            outcome.compositor_spin,
        );
        super::cascade_bridge::verify_computed_style_capabilities(id, &outcome.animated)?;

        let (new_resolved, new_tr, new_pv) = if outcome.animated == base_target {
            (target_resolved, target_tr, target_pv)
        } else {
            let diff_written = compute_diff_written(&base_target, &outcome.animated);
            let mut st = target_style;
            let mut res = target_resolved;
            let mut cur = meta.cursor;
            let parent_dir = meta
                .logical_parent
                .and_then(|parent_key| layout.cascade.cached(parent_key))
                .map_or(cascade_env.direction, |p| p.style.props.direction);
            let (tr, mut pv, _ord) = overlay_animated_computed_style(
                &outcome.animated,
                diff_written,
                parent_dir,
                meta.intrinsic_aspect_ratio,
                target_pv.as_deref(),
                target_tr.as_ref(),
                target_order,
                layout.tree.calcs_mut(),
                &mut st,
                &mut res,
                &mut cur,
            );
            apply_fixed_cb_flags(&outcome.animated, &mut res);
            res.text.direction = res.direction();
            res.text.align = physical_text_align(owner_logical_align, res.direction());
            if let Some(intrinsic) = intrinsic_opt
                && let Some(el) = layout.lookup_snapshot_element(snapshot, pk)
            {
                refresh_animated_inline_pseudos(
                    &layout.cascade,
                    cascade_env,
                    el,
                    intrinsic,
                    &outcome.animated,
                    diff_written,
                    base_target.slots != outcome.animated.slots,
                    res,
                    owner_logical_align,
                    &mut pv,
                )?;
            }
            (res, tr, pv)
        };

        let updated_computed = if outcome.animated == base_target {
            Arc::clone(&base_target)
        } else {
            outcome.animated
        };
        if cur_resolved != Some(new_resolved)
            || cur_tr != new_tr
            || cur_pv != new_pv
            || meta.computed.as_ref() != Some(&updated_computed)
        {
            if let Some(meta_mut) = layout.meta.get_mut(&tnode) {
                meta_mut.computed = Some(updated_computed);
                meta_mut.resolved = Some(new_resolved);
                meta_mut.cascade_transform = new_tr;
                meta_mut.paint_visuals = new_pv;
            }
            summary.motion_updated_nodes.push(tnode);
        }
    }

    Ok(Some(summary))
}

pub(super) fn is_closed_overlay(el: &SnapshotElement) -> bool {
    el.tag() == "overlay" && super::overlay::OverlaySpec::open_of(el).ok() != Some(true)
}

fn collect_live_presence_ids(snapshot: &PresentationSnapshot) -> HashSet<NodeId> {
    let mut ids = HashSet::new();
    let mut stack: Vec<&SnapshotElement> = Vec::new();
    for root in snapshot.roots() {
        if let SnapshotNode::Element(el) = root
            && !is_closed_overlay(el)
        {
            stack.push(el);
        }
    }
    while let Some(el) = stack.pop() {
        ids.insert(el.id());
        for child in el.children() {
            if let SnapshotNode::Element(ce) = child
                && !is_closed_overlay(ce)
            {
                stack.push(ce);
            }
        }
    }
    ids
}

fn compute_diff_written(target: &ComputedStyle, animated: &ComputedStyle) -> WrittenProperties {
    let mut out = WrittenProperties::EMPTY;
    for &prop in all_animatable_standard_props() {
        if property_differs(target, animated, AnimatableProp::Standard(prop))
            || target.has_current_color_expr(prop) != animated.has_current_color_expr(prop)
        {
            out.insert(prop);
        }
    }
    if target.paint.background_layers() != animated.paint.background_layers() {
        out.insert(StandardProperty::BackgroundImage);
    }
    if target.effects.as_deref().and_then(|e| e.mask.as_deref())
        != animated.effects.as_deref().and_then(|e| e.mask.as_deref())
    {
        out.insert(StandardProperty::MaskImage);
    }
    out
}

/// 收集以 `root` 为根的完整 Taffy 子树节点（含 `root` 本身，前序）。
pub(super) fn collect_taffy_subtree(
    tree: &crate::layout::calc_tree::CalcTaffyTree<TextContext>,
    root: TaffyNodeId,
) -> Vec<TaffyNodeId> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        out.push(node);
        if let Ok(children) = tree.children(node) {
            for &child in children.iter().rev() {
                stack.push(child);
            }
        }
    }
    out
}

/// 原子性地将已求解目标态的 `subtree_nodes`（含子树根）几何与托管包含块映射写入 L2 缓存。
pub(super) fn snapshot_target_subtree(
    layout: &mut RetainedLayout,
    subtree_nodes: &[TaffyNodeId],
) -> Result<(), SceneError> {
    clear_target_subtree(layout, subtree_nodes);
    for &tnode in subtree_nodes {
        if let Ok(l) = layout.tree.layout(tnode) {
            layout.target_layout_rects.insert(
                tnode,
                TargetLayoutBox {
                    rect: Rect::new(l.location.x, l.location.y, l.size.width, l.size.height),
                    border: l.border,
                    padding: l.padding,
                },
            );
        }
        let hoisted = layout.tree.hoisted_children(tnode).map_err(layout_error)?;
        if !hoisted.is_empty() {
            let mut list = Vec::with_capacity(hoisted.len());
            for &child in hoisted {
                layout.target_bases.insert(child, tnode);
                list.push(child);
            }
            layout.target_hoisted.insert(tnode, list);
        }
    }
    Ok(())
}

/// 从 L2 缓存中清除指定子树的全部目标布局与包含块条目。
pub(super) fn clear_target_subtree(layout: &mut RetainedLayout, subtree_nodes: &[TaffyNodeId]) {
    for &tnode in subtree_nodes {
        layout.target_layout_rects.remove(&tnode);
        layout.target_bases.remove(&tnode);
        layout.target_hoisted.remove(&tnode);
    }
}
