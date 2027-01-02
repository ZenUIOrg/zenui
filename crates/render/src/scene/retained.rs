//! 按树保留的布局状态与 delta 驱动的脏子树重排。
//!
//! `SceneCache` 为每个窗口树持有一份 [`RetainedLayout`]：Taffy 树、稳定的
//! `PresentationKey` 映射、已应用的快照根与每个节点的布局输入。快照未变时
//! 直接复用全部几何；收到与已应用 revision 连续的 `PresentationDelta` 时，
//! 只把实际改变布局输入的节点标记为脏并让 Taffy 的缓存跳过干净子树。
//!
//! 正确性优先：delta 与保留树无法逐键对应、根 key 序列变化、direction 或
//! text scale 变化时丢弃保留树全量重建，并由 `LayoutStats` 计数；viewport 与
//! DPR 变化走增量视口依赖索引与就地重排，零全量重建。全量构建与保留构建
//! 发射同一份 `Scene`；保留只减少重排，不缩短元素列表。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::Style;
use zenui_presentation::{
    NodeId, PresentationDelta, PresentationKey, PresentationSnapshot, SnapshotElement, SnapshotNode,
};
use zenui_style::Cursor;
use zenui_style::cascade::{ComputedStyle, Environment, ThemeVars, WrittenProperties};
use zenui_style::theme::Theme;

use crate::SceneError;
use crate::icon::ResolvedIconEntry;
use crate::image::ResolvedImage;
use crate::layout::calc_tree::CalcTaffyTree;
use crate::layout::geometry::{Rect, Viewport};
use crate::layout::{layout_error, text_leaf_style};
use crate::text::{TextContext, TextShaper, TextStyle};

use super::build::{Builder, GhostFixedCb, Kind, OverlayRoot, element_layout, is_overlay_element};
pub(super) use super::build::{compute_layout, compute_layout_with_ghost_bounds, count_nodes};
use super::cascade_tree::{RetainedCascadeTree, build_cascade_environment_with_theme_vars};
use super::conditions::ContainerMeasure;
use super::interaction::{InteractionPaths, SceneEnv};
use super::motion::Motion;
use super::pseudo::{PseudoNodeEntry, PseudoSlot};
use super::retained_diff::{DiffOutcome, diff_snapshots};
use super::style::{Intrinsic, ResolvedStyle, SizeContext};

/// 一个保留节点的布局输入与上次解析结果。
///
/// `style` / `text` 是 Taffy 的输入：只有它们变化才需要重排该节点。
/// `resolved` 是绘制输入，颜色变化只更新它，不弄脏几何。
pub(super) struct NodeMeta {
    pub(super) kind: Kind,
    pub(super) snapshot_key: Option<PresentationKey>,
    pub(super) intrinsic: Option<Intrinsic>,
    pub(super) style: Option<Style>,
    pub(super) order: i32,
    pub(super) text: Option<TextContext>,
    pub(super) resolved: Option<ResolvedStyle>,
    pub(super) cascade_transform: Option<crate::scene::motion::CascadeTransform>,
    pub(super) paint_visuals: Option<Arc<super::PaintVisuals>>,
    /// 当前帧实时级联计算样式（动效激活时指向采样态，否则共享目标态 `Arc`）。
    pub(super) computed: Option<Arc<ComputedStyle>>,
    /// 伪元素目标级联计算样式（元素直接读 `cascade.cached`）。
    pub(super) target_computed: Option<Arc<ComputedStyle>>,
    /// 动效叠加前的目标 Taffy 样式、槽位前快照、排序、文本与绘制样式。
    pub(super) target_style: Option<Style>,
    pub(super) pre_gutter_box: Option<super::scroll_snap::PreGutterBox>,
    pub(super) target_order: i32,
    pub(super) target_text: Option<TextContext>,
    pub(super) target_resolved: Option<ResolvedStyle>,
    pub(super) target_cascade_transform: Option<crate::scene::motion::CascadeTransform>,
    pub(super) target_paint_visuals: Option<Arc<super::PaintVisuals>>,
    pub(super) written_explicit: WrittenProperties,
    pub(super) intrinsic_aspect_ratio: Option<f32>,
    pub(super) owner_logical_align: zenui_style::cascade::TextAlignVal,
    pub(super) logical_parent: Option<PresentationKey>,
    pub(super) child_index: usize,
    pub(super) icon: Option<ResolvedIconEntry>,
    pub(super) image: Option<ResolvedImage>,
    pub(super) cursor: Option<Cursor>,
    pub(super) cursor_control: bool,
    pub(super) slide: Option<crate::scene::motion::SlideSide>,
    pub(super) hit_transparent: bool,
    pub(super) child_keys: Vec<PresentationKey>,
    pub(super) size_context: SizeContext,
}

/// L2 目标布局缓存条目：保存目标态几何与边框/内边距，供焦点显露、滚动与 `transform-box` 使用。
#[derive(Clone, Copy, Debug)]
pub(super) struct TargetLayoutBox {
    pub(super) rect: Rect,
    pub(super) border: taffy::Rect<f32>,
    pub(super) padding: taffy::Rect<f32>,
}

impl NodeMeta {
    fn empty(
        kind: Kind,
        logical_parent: Option<PresentationKey>,
        child_index: usize,
        size_context: SizeContext,
    ) -> Self {
        Self {
            kind,
            snapshot_key: None,
            intrinsic: None,
            style: None,
            order: 0,
            text: None,
            resolved: None,
            cascade_transform: None,
            paint_visuals: None,
            computed: None,
            target_computed: None,
            target_style: None,
            pre_gutter_box: None,
            target_order: 0,
            target_text: None,
            target_resolved: None,
            target_cascade_transform: None,
            target_paint_visuals: None,
            written_explicit: WrittenProperties::EMPTY,
            intrinsic_aspect_ratio: None,
            owner_logical_align: zenui_style::cascade::TextAlignVal::Start,
            logical_parent,
            child_index,
            icon: None,
            image: None,
            cursor: None,
            cursor_control: false,
            slide: None,
            hit_transparent: false,
            child_keys: Vec::new(),
            size_context,
        }
    }

    pub(super) fn element_skeleton(
        id: NodeId,
        snapshot_key: PresentationKey,
        intrinsic: Intrinsic,
        logical_parent: Option<PresentationKey>,
        child_index: usize,
        child_keys: Vec<PresentationKey>,
        size_context: SizeContext,
    ) -> Self {
        Self {
            snapshot_key: Some(snapshot_key),
            intrinsic: Some(intrinsic),
            child_keys,
            ..Self::empty(Kind::Element(id), logical_parent, child_index, size_context)
        }
    }

    pub(super) fn text_leaf(
        context: TextContext,
        logical_parent: Option<PresentationKey>,
        child_index: usize,
        size_context: SizeContext,
    ) -> Self {
        Self {
            text: Some(context.clone()),
            target_text: Some(context),
            ..Self::empty(Kind::Text, logical_parent, child_index, size_context)
        }
    }
}

/// 一棵树的保留布局状态；随 `SceneCache` 与窗口树同生共死。
pub(super) struct RetainedLayout {
    /// 这份状态对应的已应用快照根；相等性用 `Arc` 快路径。
    pub(super) snapshot: PresentationSnapshot,
    pub(super) viewport: Viewport,
    /// 文本缩放是布局输入；变化走全量重建。
    pub(super) text_scale: u16,
    /// 界面方向是布局与文本对齐输入；变化走全量重建。
    pub(super) direction: zenui_style::Direction,
    /// 高对比度、强制颜色与减少动态偏好驱动 `@media (prefers-contrast)` / `(forced-colors)` / `(prefers-reduced-motion)`。
    high_contrast: bool,
    forced_colors: bool,
    system_colors: Option<zenui_style::cascade::SystemColorPalette>,
    reduced_motion: bool,
    /// 上次构建的焦点可见性、指针瞬态与交互路径，用于只重解析受影响的样式。
    focus_visible: bool,
    hovered: Option<NodeId>,
    pressed: Option<NodeId>,
    drag_over: Option<NodeId>,
    hover_path: Vec<NodeId>,
    press_path: Vec<NodeId>,
    /// class token 解析使用的主题；变化时重解析全部元素。
    theme: Theme,
    /// 与 `theme` 同步缓存的级联 `ThemeVars`（悬停/按下/焦点刷新零重复投影分配）。
    theme_vars: Arc<ThemeVars>,
    /// 随 `SceneCache` 固定的 `TextAssets` 字体族白名单（未配置资产时为 `None`）。
    registered_fonts: Option<Arc<[String]>>,
    /// 上次同步的 `IconRegistry::version()`，用于 O(1) 判定是否仅需刷新 `icon_nodes`。
    icons_version: u64,
    /// 上次同步的 `ImageRegistry::version()`，用于 O(1) 判定是否仅需刷新 `image_nodes`。
    images_version: u64,
    /// 当前保留树中所有 `<icon>` 对应的 Taffy 节点集合（增删节点同步维护）。
    pub(super) icon_nodes: HashSet<TaffyNodeId>,
    /// 当前保留树中所有 `<image>` 对应的 Taffy 节点集合（增删节点同步维护）。
    pub(super) image_nodes: HashSet<TaffyNodeId>,
    /// 保留式级联元素树；快照不含任何新级联元素时保持空树零开销。
    pub(super) cascade: RetainedCascadeTree,
    /// 上次尺寸条件解析使用的声明容器内容盒；视口尺寸条件不读取它。
    ///
    /// 映射按容器 Node ID 索引，只含 `container`/`container-size` 元素。
    /// 第二次布局把新测量写回这里，作为下一次样式解析的缓存身份。
    pub(super) measures: HashMap<NodeId, ContainerMeasure>,
    /// 快照里是否有 container 尺寸条件；没有时跳过测量与第二次布局。
    pub(super) size_conditions: bool,
    /// 顶层元素的 key 顺序；根序列变化走全量重建。
    root_keys: Vec<PresentationKey>,
    /// 合成根；它不进入 `meta`，也不计入重算节点数。
    pub(super) root: TaffyNodeId,
    pub(super) tree: CalcTaffyTree<TextContext>,
    /// key → Taffy 节点。
    pub(super) nodes: HashMap<PresentationKey, TaffyNodeId>,
    /// Taffy 节点 → 布局输入；只含元素与文本节点。
    pub(super) meta: HashMap<TaffyNodeId, NodeMeta>,
    /// 与页面根断开的 overlay 子树根；成员资格供层叠与发射查询。
    pub(super) overlays: Vec<OverlayRoot>,
    /// 挂接在源元素 Taffy 节点下的 `::before` / `::after` 合成节点记录。
    pub(super) pseudo_nodes: HashMap<(TaffyNodeId, PseudoSlot), PseudoNodeEntry>,
    /// L2 目标布局缓存：仅在存在活动布局/文本动画时缓存一次目标态的几何、包含块映射与浮层放置矩形。
    pub(super) target_layout_rects: HashMap<TaffyNodeId, TargetLayoutBox>,
    pub(super) target_bases: HashMap<TaffyNodeId, TaffyNodeId>,
    pub(super) target_hoisted: HashMap<TaffyNodeId, Vec<TaffyNodeId>>,
    pub(super) target_overlay_rects: HashMap<
        TaffyNodeId,
        (
            super::overlay::OverlayPlacementKey,
            Option<super::overlay::AnchorGeometry>,
            Rect,
        ),
    >,
    pub(super) target_layout_dirty: bool,
    pub(super) has_active_layout_animation: bool,
    /// 非 overlay 退出幽灵合成根的父容器内容宽度；常规主场景与 overlay 幽灵为 `None`。
    pub(super) ghost_root_width: Option<f32>,
    /// 非 overlay 退出幽灵卸载前最近 `establishes_fixed_cb` 祖先快照；无此类祖先时为 `None`。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) ghost_fixed_cb: Option<GhostFixedCb>,
    /// 本帧样式刷新脏节点集合（供 O(K) 增量动效与 Tier 1A/1B 增量发射直接消费）。
    pub(super) last_style_dirty_nodes: Vec<TaffyNodeId>,
    /// 本帧是否经历了全量构建、全局变更或拓扑 delta（为真时禁止增量动效与增量发射）。
    pub(super) last_layout_was_full: bool,
    /// 当前级联树内是否存在任意 Presence 入场/退场节点（为假时跳过全树 Presence 扫描）。
    pub(super) any_presence_nodes: bool,
    /// 本帧视口变化是否跨过了包裹 `@keyframes` 的 `@media` 断点。
    pub(super) keyframes_media_crossed: bool,
}

/// 快照的 key 索引；保留构建按 key 定位节点与父节点。
pub(super) struct SnapshotIndex<'a> {
    nodes: HashMap<PresentationKey, &'a SnapshotNode>,
    parents: HashMap<PresentationKey, PresentationKey>,
}

impl<'a> SnapshotIndex<'a> {
    pub(super) fn new(snapshot: &'a PresentationSnapshot) -> Self {
        fn collect<'a>(
            node: &'a SnapshotNode,
            parent: Option<PresentationKey>,
            index: &mut SnapshotIndex<'a>,
        ) {
            let key = node.key();
            index.nodes.insert(key, node);
            if let Some(parent) = parent {
                index.parents.insert(key, parent);
            }
            if let SnapshotNode::Element(element) = node {
                for child in element.children() {
                    collect(child, Some(key), index);
                }
            }
        }
        let mut index = Self {
            nodes: HashMap::new(),
            parents: HashMap::new(),
        };
        for root in snapshot.roots() {
            collect(root, None, &mut index);
        }
        index
    }

    /// 一个 key 的父元素 key；顶层元素返回 `None`。
    pub(super) fn parent(&self, key: PresentationKey) -> Option<PresentationKey> {
        self.parents.get(&key).copied()
    }
}

impl RetainedLayout {
    /// 从零构建一棵保留树；首帧、重新显示与所有回退路径共用。
    pub(super) fn full(
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
    ) -> Result<(Self, u64, u64), SceneError> {
        Self::full_with_root_context(snapshot, viewport, env, paths, motion, shaper, None)
    }

    /// 同 [`Self::full`]，额外支持为独立退出幽灵微场景注入卸载前父级上下文与父容器尺寸。
    pub(super) fn full_with_root_context(
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
        ghost_ctx: Option<super::build::GhostRootContext<'_>>,
    ) -> Result<(Self, u64, u64), SceneError> {
        let registered_fonts = shaper.registered_fonts();
        let ghost_root_width = ghost_ctx
            .as_ref()
            .and_then(|c| c.container_size.map(|(w, _)| w));
        let ghost_fixed_cb = ghost_ctx.as_ref().and_then(|c| c.fixed_cb);
        let mut builder = Builder::new(snapshot, env, paths, viewport, registered_fonts.clone());
        if let Some(ctx) = ghost_ctx {
            builder = builder.with_ghost_root_context(ctx);
        }
        let root = builder.build_roots()?;
        let _ = motion;
        compute_layout_with_ghost_bounds(
            &mut builder.tree,
            root,
            viewport,
            ghost_root_width,
            ghost_fixed_cb,
            shaper,
        )?;
        // overlay 子树与页面根断开，不计入页面布局；它们每次场景构建都会
        // 重新测量，由发射阶段把节点数补进 LayoutStats。
        let overlay_nodes: u64 = builder
            .overlays
            .iter()
            .map(|overlay| count_nodes(&builder.tree, overlay.node))
            .sum();
        let nodes_recomputed = (builder.meta.len() as u64).saturating_sub(overlay_nodes);
        let styles_resolved = builder.styles_resolved;
        let overlays = std::mem::take(&mut builder.overlays);
        let any_presence_nodes = builder.cascade.has_any_presence();
        let size_conditions = builder.cascade.has_any_container_queries();
        let mut icon_nodes = HashSet::new();
        let mut image_nodes = HashSet::new();
        for (&tnode, meta) in &builder.meta {
            match meta.intrinsic {
                Some(Intrinsic::Icon) => {
                    icon_nodes.insert(tnode);
                }
                Some(Intrinsic::Image) => {
                    image_nodes.insert(tnode);
                }
                _ => {}
            }
        }
        let state = Self {
            snapshot: snapshot.clone(),
            viewport,
            text_scale: env.text_scale_percent(),
            direction: env.direction(),
            high_contrast: env.high_contrast(),
            forced_colors: env.forced_colors(),
            system_colors: env.system_colors(),
            reduced_motion: env.reduced_motion(),
            focus_visible: env.focus_visible(),
            hovered: env.hovered(),
            pressed: env.pressed(),
            drag_over: env.drag_over(),
            theme: env.theme().clone(),
            theme_vars: builder.theme_vars,
            registered_fonts,
            icons_version: env.icons().version(),
            images_version: env.images().version(),
            icon_nodes,
            image_nodes,
            cascade: builder.cascade,
            hover_path: paths.hover_path().to_vec(),
            press_path: paths.press_path().to_vec(),
            measures: HashMap::new(),
            size_conditions,
            root_keys: snapshot.roots().iter().map(SnapshotNode::key).collect(),
            root,
            tree: builder.tree,
            nodes: builder.nodes,
            meta: builder.meta,
            overlays,
            pseudo_nodes: builder.pseudo_nodes,
            target_layout_rects: HashMap::new(),
            target_bases: HashMap::new(),
            target_hoisted: HashMap::new(),
            target_overlay_rects: HashMap::new(),
            target_layout_dirty: true,
            has_active_layout_animation: false,
            ghost_root_width,
            ghost_fixed_cb,
            last_style_dirty_nodes: Vec::new(),
            last_layout_was_full: true,
            any_presence_nodes,
            keyframes_media_crossed: false,
        };
        Ok((state, nodes_recomputed, styles_resolved))
    }

    /// 复用缓存 `ThemeVars` 构建级联求值环境（仅当主题变更或尚未初始化时重新投影）。
    pub(super) fn cascade_env_for(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
    ) -> Environment {
        if self.theme != *env.theme() || self.theme_vars.is_empty() {
            self.theme_vars = env.theme().to_cascade_theme_vars_cached();
        }
        build_cascade_environment_with_theme_vars(
            snapshot,
            viewport,
            env,
            Arc::clone(&self.theme_vars),
            self.registered_fonts.clone(),
        )
    }

    /// 同一快照根下的重建：增量处理视口/DPR 变更、焦点与交互路径影响的样式。
    ///
    /// 外观切换会重解析全部元素（颜色可以来自 `dark:` 声明），但只有解析
    /// 后的 Taffy 样式真的变化时才弄脏节点；视口逻辑尺寸变化时只更新合成根
    /// 并增量重解析真正依赖视口/跨断点的元素。返回 `(失效布局节点数, 样式解析次数)`。
    pub(super) fn refresh(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
    ) -> Result<(u64, u64), SceneError> {
        self.last_style_dirty_nodes.clear();
        self.last_layout_was_full = false;
        self.keyframes_media_crossed = false;
        let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
        let (styles_resolved, viewport_size_changed) =
            self.refresh_styles(snapshot, viewport, env, paths, motion, &mut invalidated)?;
        if !invalidated.is_empty() || viewport_size_changed {
            compute_layout(&mut self.tree, self.root, viewport, shaper)?;
        }
        self.record_inputs(snapshot, env, paths);
        Ok((invalidated.len() as u64, styles_resolved))
    }

    /// 增量应用视口或 DPR 变化：更新合成根尺寸、收集受 `@media` 断点跨越与动态视口轴影响的
    /// 级联脏节点，返回视口逻辑宽/高是否发生变化（纯 DPR 变更返回 `false` 以跳过 Taffy 重排）。
    pub(super) fn apply_viewport_change(
        &mut self,
        viewport: Viewport,
        env: &SceneEnv,
        dirty: &mut BTreeSet<zenui_style::cascade::NodeId>,
    ) -> Result<bool, SceneError> {
        if self.viewport == viewport {
            return Ok(false);
        }
        let old_vp = self.viewport;
        self.viewport = viewport;
        let size_changed =
            old_vp.width() != viewport.width() || old_vp.height() != viewport.height();
        self.last_layout_was_full = true;
        if self.cascade.is_active() {
            let outcome = self.cascade.collect_viewport_dirty(old_vp, viewport, dirty);
            if outcome.keyframes_media_crossed {
                self.keyframes_media_crossed = true;
            }
        }
        if size_changed {
            let mut style = crate::layout::root_style(viewport, env.direction());
            if let Some(ghost_w) = self.ghost_root_width {
                style.size.width = taffy::style::Dimension::length(ghost_w);
            }
            self.tree
                .set_style(self.root, style)
                .map_err(layout_error)?;
            self.target_layout_dirty = true;
        }
        if size_changed || !dirty.is_empty() {
            let has_containers =
                self.cascade.has_any_container_queries() || !self.measures.is_empty();
            if has_containers {
                self.size_conditions = true;
                // 保持与全量 `Scene::build_with` 两阶段 `@container` 语义严格一致：
                // 视口尺寸或跨越 DPR `@media` 断点前先清空上一帧缓存的容器实测尺寸并唤醒容器查询节点，
                // 杜绝 Phase 1 沿用陈旧 `container_size` 造成内容定宽容器滞回或 `cq*` 基准漂移。
                self.measures.clear();
                self.cascade.clear_container_measures();
                self.cascade.enqueue_container_query_nodes(dirty);
            } else if size_changed {
                self.size_conditions = false;
            }
        }
        Ok(size_changed)
    }

    /// 记录本次构建的样式环境，供下一次构建只重解析真正变化的节点。
    pub(super) fn record_inputs(
        &mut self,
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) {
        self.snapshot = snapshot.clone();
        self.direction = env.direction();
        self.high_contrast = env.high_contrast();
        self.forced_colors = env.forced_colors();
        self.system_colors = env.system_colors();
        self.reduced_motion = env.reduced_motion();
        self.focus_visible = env.focus_visible();
        self.hovered = env.hovered();
        self.pressed = env.pressed();
        self.drag_over = env.drag_over();
        self.hover_path = paths.hover_path().to_vec();
        self.press_path = paths.press_path().to_vec();
        if self.theme != *env.theme() {
            self.theme = env.theme().clone();
        }
        self.icons_version = env.icons().version();
        self.images_version = env.images().version();
    }

    /// 共享增量注册表刷新入口（由全部 4 条保留入口共同调用，防止任何增量路径静默丢弃版本变更）：
    /// - 仅 `icons_version` 变化：只重解析 `icon_nodes` 并推入 `last_style_dirty_nodes`（0 布局、0 级联）；
    /// - `images_version` 变化：重解析 `image_nodes`；尺寸与占位态均未变时就地更新并推入 `last_style_dirty_nodes`
    ///   （0 布局、0 级联）；若固有 `(width, height)` 或占位态变化，统一路由到单源
    ///   `run_cascade_dirty_worklist` -> `element_layout` 管线（零影子重排逻辑）。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn refresh_registry_nodes(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        cascade_env: &Environment,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<u64, SceneError> {
        let icons_changed = self.icons_version != env.icons().version();
        let images_changed = self.images_version != env.images().version();
        if !icons_changed && !images_changed {
            return Ok(0);
        }

        // Phase 1（纯只读解析与校验）：在全部图标与图像均校验通过前不修改任何 `RetainedLayout` 节点元数据，
        // 保持内部保留树强异常安全（无部分写入），防止后续节点返回 `UnknownIcon` / `UnknownImage` 时留下半提交脏状态。
        let mut pending_icon_updates: Vec<(TaffyNodeId, ResolvedIconEntry)> = Vec::new();
        if icons_changed && !self.icon_nodes.is_empty() {
            let mut icon_list: Vec<TaffyNodeId> = self.icon_nodes.iter().copied().collect();
            crate::sort_util::sort_taffy_nodes(&mut icon_list);
            for tnode in icon_list {
                let Some(key) = self.meta.get(&tnode).and_then(|m| m.snapshot_key) else {
                    continue;
                };
                let Some(element) = self.lookup_snapshot_element(snapshot, key) else {
                    continue;
                };
                let fresh_icon = super::build::resolve_icon(element, env)?;
                if self
                    .meta
                    .get(&tnode)
                    .is_some_and(|meta| meta.icon.as_ref() != Some(&fresh_icon))
                {
                    pending_icon_updates.push((tnode, fresh_icon));
                }
            }
        }

        let mut in_place_image_updates: Vec<(TaffyNodeId, ResolvedImage)> = Vec::new();
        let mut fallback_layout_image_updates: Vec<(TaffyNodeId, ResolvedImage)> = Vec::new();
        let mut layout_dirty_cascade: BTreeSet<zenui_style::cascade::NodeId> = BTreeSet::new();
        if images_changed && !self.image_nodes.is_empty() {
            let mut image_list: Vec<TaffyNodeId> = self.image_nodes.iter().copied().collect();
            crate::sort_util::sort_taffy_nodes(&mut image_list);
            for tnode in image_list {
                let Some(key) = self.meta.get(&tnode).and_then(|m| m.snapshot_key) else {
                    continue;
                };
                let Some(element) = self.lookup_snapshot_element(snapshot, key) else {
                    continue;
                };
                let fresh_image = super::build::resolve_image(element, env)?;
                let (unchanged, layout_or_placeholder_changed) =
                    match self.meta.get(&tnode).and_then(|m| m.image.as_ref()) {
                        Some(old) if old == &fresh_image => (true, false),
                        Some(old) => (
                            false,
                            old.size() != fresh_image.size()
                                || old.is_placeholder() != fresh_image.is_placeholder(),
                        ),
                        None => (false, true),
                    };
                if unchanged {
                    continue;
                }
                if layout_or_placeholder_changed {
                    if let Some(cid) = self.cascade.node_of_key(key) {
                        layout_dirty_cascade.insert(cid);
                    } else {
                        fallback_layout_image_updates.push((tnode, fresh_image));
                    }
                } else {
                    in_place_image_updates.push((tnode, fresh_image));
                }
            }
        }

        // Phase 2（原子提交）：先执行可能返回错误的单源级联布局重算，全部成功后再落地纯绘制就地更新。
        let mut styles_resolved = 0u64;
        if !layout_dirty_cascade.is_empty() {
            styles_resolved += self.run_cascade_dirty_worklist(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                cascade_env,
                layout_dirty_cascade,
                invalidated,
            )?;
        }
        for (tnode, fresh_icon) in pending_icon_updates {
            if let Some(meta) = self.meta.get_mut(&tnode) {
                meta.icon = Some(fresh_icon);
                self.last_style_dirty_nodes.push(tnode);
            }
        }
        for (tnode, fresh_image) in in_place_image_updates {
            if let Some(meta) = self.meta.get_mut(&tnode) {
                meta.image = Some(fresh_image);
                self.last_style_dirty_nodes.push(tnode);
            }
        }
        for (tnode, fresh_image) in fallback_layout_image_updates {
            if let Some(meta) = self.meta.get_mut(&tnode) {
                meta.image = Some(fresh_image);
                self.last_layout_was_full = true;
                invalidate(&self.tree, self.root, tnode, invalidated);
            }
        }

        Ok(styles_resolved)
    }

    /// 重解析由视口、外观、焦点与交互路径驱动的样式。
    ///
    /// 外观变化可以来自 `dark:` 声明，因此重解析全部元素；视口变化仅重解析跨断点或
    /// 依赖变化视口轴的元素；其余输入只影响焦点节点与路径成员。返回 `(样式解析次数, 视口逻辑尺寸是否变化)`。
    fn refresh_styles(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(u64, bool), SceneError> {
        let viewport_changed = self.viewport != viewport;
        let global_changed = self.snapshot.appearance() != snapshot.appearance()
            || self.theme != *env.theme()
            || self.high_contrast != env.high_contrast()
            || self.forced_colors != env.forced_colors()
            || self.system_colors != env.system_colors()
            || self.reduced_motion != env.reduced_motion();
        let registries_changed = self.icons_version != env.icons().version()
            || self.images_version != env.images().version();
        let old_focus = self.snapshot.focus();
        let new_focus = snapshot.focus();
        let focus_changed = old_focus != new_focus || self.focus_visible != env.focus_visible();
        let paths_changed =
            self.hover_path != paths.hover_path() || self.press_path != paths.press_path();
        let pointer_changed = self.hovered != env.hovered()
            || self.pressed != env.pressed()
            || self.drag_over != env.drag_over();

        let mut vp_dirty = BTreeSet::new();
        let viewport_size_changed = if viewport_changed {
            self.apply_viewport_change(viewport, env, &mut vp_dirty)?
        } else {
            false
        };

        if self.cascade.is_active() {
            if !viewport_changed
                && !global_changed
                && !registries_changed
                && !focus_changed
                && !paths_changed
                && !pointer_changed
            {
                return Ok((0, false));
            }
            let cascade_env = self.cascade_env_for(snapshot, viewport, env);
            if !global_changed {
                let mut resolved =
                    if viewport_changed || focus_changed || paths_changed || pointer_changed {
                        self.refresh_cascade_incremental(
                            snapshot,
                            viewport,
                            env,
                            paths,
                            motion,
                            &cascade_env,
                            vp_dirty,
                            invalidated,
                        )?
                    } else {
                        0
                    };
                if registries_changed {
                    resolved += self.refresh_registry_nodes(
                        snapshot,
                        viewport,
                        env,
                        paths,
                        motion,
                        &cascade_env,
                        invalidated,
                    )?;
                }
                return Ok((resolved, viewport_size_changed));
            }
            let mut ignored_dirty = BTreeSet::new();
            self.last_layout_was_full = true;
            self.cascade.sync_interaction_incremental(
                snapshot,
                env,
                paths,
                &cascade_env,
                &mut ignored_dirty,
            );
            let resolved = self.refresh_all_top_down(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                invalidated,
            )?;
            return Ok((resolved, viewport_size_changed));
        }
        Ok((0, viewport_size_changed))
    }

    /// 应用一个与已应用 revision 连续的 delta。
    ///
    /// `Ok(None)` 表示无法证明保留树与该 delta 对应；调用方丢弃保留状态
    /// 全量重建。此时可能已经移除了被删节点，但整份状态随后被替换，不会
    /// 留下可观察的混合状态。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_apply(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: &PresentationDelta,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
    ) -> Result<Option<(u64, u64)>, SceneError> {
        if delta.from_revision() != self.snapshot.revision()
            || delta.to_revision() != snapshot.revision()
        {
            return Ok(None);
        }
        let root_keys: Vec<PresentationKey> =
            snapshot.roots().iter().map(SnapshotNode::key).collect();
        if root_keys != self.root_keys {
            return Ok(None);
        }
        // 在线紧凑回收 `CalcArena`：拖拽或动画期间只回收历史失效槽位，不再触发全量重建；
        // 仅当活跃条目本身仍超出硬安全上限时才回退全量重建。
        if self.calc_arena_oversized() {
            self.compact_calc_arena();
            if self.calc_arena_hard_oversized() {
                return Ok(None);
            }
        }
        self.keyframes_media_crossed = false;

        let was_cascade_active = self.cascade.is_active();
        let snapshot_has_cascade = !snapshot.roots().is_empty();
        let global_changed = self.snapshot.appearance() != snapshot.appearance()
            || self.theme != *env.theme()
            || self.high_contrast != env.high_contrast()
            || self.forced_colors != env.forced_colors()
            || self.system_colors != env.system_colors()
            || self.reduced_motion != env.reduced_motion();

        if was_cascade_active && snapshot_has_cascade && !global_changed {
            match diff_snapshots(&self.snapshot, snapshot, delta, &self.nodes) {
                DiffOutcome::Mismatch => return Ok(None),
                DiffOutcome::Fast(diff) => {
                    return self.try_apply_fast_diff(
                        snapshot, delta, diff, viewport, env, paths, motion, shaper,
                    );
                }
                DiffOutcome::FallbackToIndex => {}
            }
        }

        self.try_apply_with_index(snapshot, delta, viewport, env, paths, motion, shaper)
    }

    /// 传统 `SnapshotIndex` 兜底路径（仅用于跨父重挂载、全局主题与拓扑同时变更或非标准测试 delta）。
    #[allow(clippy::too_many_arguments)]
    fn try_apply_with_index(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: &PresentationDelta,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        shaper: &mut TextShaper,
    ) -> Result<Option<(u64, u64)>, SceneError> {
        let index = SnapshotIndex::new(snapshot);
        let removed: HashSet<PresentationKey> = delta.removed().iter().copied().collect();
        let inserted: HashSet<PresentationKey> = delta.inserted().iter().copied().collect();
        // delta 必须是保留状态到新快照的完整变化集：任何一侧独有的节点都必须
        // 出现在 removed/inserted 里，否则它来自另一个基线代际，增量结果无法
        // 证明与全量构建一致。
        for key in self.nodes.keys() {
            if !index.nodes.contains_key(key) && !removed.contains(key) {
                return Ok(None);
            }
        }
        for key in index.nodes.keys() {
            if !self.nodes.contains_key(key) && !inserted.contains(key) {
                return Ok(None);
            }
        }
        for key in delta.changed() {
            if !index.nodes.contains_key(key) || !self.nodes.contains_key(key) {
                return Ok(None);
            }
        }
        for key in delta.layout_roots() {
            if index.nodes.contains_key(key) {
                if !self.nodes.contains_key(key) && !inserted.contains(key) {
                    return Ok(None);
                }
            } else if !removed.contains(key) {
                return Ok(None);
            }
        }
        for key in delta.inserted() {
            if !index.nodes.contains_key(key) || self.nodes.contains_key(key) {
                return Ok(None);
            }
            match index.parents.get(key) {
                Some(parent) if inserted.contains(parent) => {}
                Some(parent) if self.nodes.contains_key(parent) => {}
                _ => return Ok(None),
            }
        }

        // 删除留下的父链缓存由 Taffy 清除，但重排只在本次构建确有失效时
        // 触发，因此这里把幸存的祖先计入失效集合；被删除的子树不计数。
        let mut invalidated: HashSet<TaffyNodeId> = HashSet::new();
        let mut removed_nodes: HashSet<TaffyNodeId> = HashSet::new();
        for key in delta.removed() {
            if let Some(node) = self.nodes.remove(key) {
                let mut parent = self.tree.parent(node);
                while let Some(ancestor) = parent {
                    if ancestor == self.root {
                        break;
                    }
                    invalidated.insert(ancestor);
                    parent = self.tree.parent(ancestor);
                }
                self.remove_pseudo_nodes_for(node, &mut removed_nodes)?;
                removed_nodes.insert(node);
                self.icon_nodes.remove(&node);
                self.image_nodes.remove(&node);
                self.meta.remove(&node);
                self.tree.remove(node).map_err(layout_error)?;
                self.target_layout_dirty = true;
            }
        }
        invalidated.retain(|node| !removed_nodes.contains(node));
        // 已删除的 overlay 根不再是场景栈的一部分；仍在保留树里的根保持。
        self.overlays
            .retain(|overlay| self.nodes.contains_key(&overlay.key));

        let was_cascade_active = self.cascade.is_active();
        let snapshot_has_cascade = !snapshot.roots().is_empty();
        let global_changed = self.snapshot.appearance() != snapshot.appearance()
            || self.theme != *env.theme()
            || self.high_contrast != env.high_contrast()
            || self.forced_colors != env.forced_colors()
            || self.system_colors != env.system_colors()
            || self.reduced_motion != env.reduced_motion();
        let child_order_changed = delta.changed().iter().any(|key| {
            let Some(SnapshotNode::Element(el)) = index.nodes.get(key).copied() else {
                return false;
            };
            let Some(&tnode) = self.nodes.get(key) else {
                return false;
            };
            let Some(meta) = self.meta.get(&tnode) else {
                return false;
            };
            meta.child_keys.len() != el.child_count()
                || meta
                    .child_keys
                    .iter()
                    .copied()
                    .ne(el.children().map(SnapshotNode::key))
        });
        let row_bands_changed = !self.snapshot.row_bands_eq(snapshot);

        let mut vp_dirty = BTreeSet::new();
        let old_vp = self.viewport;
        let viewport_size_changed = self.apply_viewport_change(viewport, env, &mut vp_dirty)?;
        let viewport_changed = self.viewport != old_vp;

        if was_cascade_active
            && snapshot_has_cascade
            && !global_changed
            && delta.inserted().is_empty()
            && delta.removed().is_empty()
            && !child_order_changed
            && !row_bands_changed
        {
            let cascade_env = self.cascade_env_for(snapshot, viewport, env);
            self.last_style_dirty_nodes.clear();
            if !viewport_changed && vp_dirty.is_empty() {
                self.last_layout_was_full = false;
            }
            self.size_conditions =
                self.cascade.has_any_container_queries() || !self.measures.is_empty();
            self.any_presence_nodes = self.cascade.has_any_presence();
            let Some(mut styles_resolved) = self.try_apply_cascade_non_topology(
                snapshot,
                delta,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                vp_dirty,
                &mut invalidated,
            )?
            else {
                return Ok(None);
            };
            styles_resolved += self.refresh_registry_nodes(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                &mut invalidated,
            )?;
            if !invalidated.is_empty() || viewport_size_changed {
                compute_layout(&mut self.tree, self.root, viewport, shaper)?;
            }
            self.record_inputs(snapshot, env, paths);
            return Ok(Some((invalidated.len() as u64, styles_resolved)));
        }

        let cascade_env = if snapshot_has_cascade {
            self.cascade_env_for(snapshot, viewport, env)
        } else {
            Environment::default()
        };
        if !snapshot_has_cascade {
            if was_cascade_active {
                self.cascade = RetainedCascadeTree::empty();
            }
        } else if !was_cascade_active
            || !delta.inserted().is_empty()
            || !delta.removed().is_empty()
            || child_order_changed
            || row_bands_changed
        {
            self.cascade = RetainedCascadeTree::build(snapshot, env, paths, &cascade_env);
        } else {
            let mut ignored_dirty = BTreeSet::new();
            let mut need_rel_rebuild = false;
            for key in delta.changed() {
                match index.nodes.get(key).copied() {
                    Some(SnapshotNode::Element(el)) => {
                        need_rel_rebuild |= self.cascade.sync_element_facts_incremental(
                            el,
                            snapshot,
                            env,
                            paths,
                            &cascade_env,
                            &mut ignored_dirty,
                        );
                    }
                    Some(SnapshotNode::Text(_)) => {
                        if let Some(parent_key) = index.parent(*key)
                            && let Some(SnapshotNode::Element(parent_el)) =
                                index.nodes.get(&parent_key).copied()
                        {
                            need_rel_rebuild |= self.cascade.sync_element_facts_incremental(
                                parent_el,
                                snapshot,
                                env,
                                paths,
                                &cascade_env,
                                &mut ignored_dirty,
                            );
                        }
                    }
                    None => {}
                }
            }
            if need_rel_rebuild {
                self.cascade.rebuild_relation_facts(snapshot, &cascade_env);
            }
            self.cascade.sync_interaction_incremental(
                snapshot,
                env,
                paths,
                &cascade_env,
                &mut ignored_dirty,
            );
        }

        let mut dirty: HashSet<PresentationKey> = HashSet::new();
        let mut candidates: Vec<PresentationKey> = delta
            .changed()
            .iter()
            .chain(delta.layout_roots())
            .copied()
            .collect();
        candidates.sort_unstable();
        candidates.dedup();
        let mut styles_resolved = 0u64;
        let mut texts: Vec<(PresentationKey, String)> = Vec::new();
        for key in candidates {
            if removed.contains(&key) {
                continue;
            }
            let Some(node) = index.nodes.get(&key).copied() else {
                continue;
            };
            match node {
                SnapshotNode::Element(element) => {
                    let tnode = self.nodes[&key];
                    let intrinsic = Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                        SceneError::UnsupportedTag {
                            node: element.id(),
                            tag: element.tag(),
                        }
                    })?;
                    let meta = self.meta.get_mut(&tnode).expect("a retained element node");
                    if meta.intrinsic != Some(intrinsic) {
                        return Ok(None);
                    }
                    meta.logical_parent = index.parent(key);
                    if meta.child_keys.len() != element.child_count()
                        || meta
                            .child_keys
                            .iter()
                            .copied()
                            .ne(element.children().map(SnapshotNode::key))
                    {
                        dirty.insert(key);
                    }
                }
                SnapshotNode::Text(text) => texts.push((key, text.text().to_owned())),
            }
        }
        for (key, text) in texts {
            let Some(tnode) = self.nodes.get(&key).copied() else {
                continue;
            };
            let parent_style = index
                .parents
                .get(&key)
                .and_then(|parent| self.nodes.get(parent))
                .and_then(|node| self.meta.get(node))
                .and_then(|meta| meta.resolved)
                .map(ResolvedStyle::text_style)
                .unwrap_or(TextStyle::DEFAULT);
            let desired = TextContext::new(text, parent_style);
            let meta = self.meta.get_mut(&tnode).expect("a retained text node");
            let changed = meta.target_text.as_ref().is_none_or(|current| {
                current.text != desired.text || current.style != desired.style
            });
            if changed {
                meta.text = Some(desired.clone());
                meta.target_text = Some(desired);
                self.target_layout_dirty = true;
                dirty.insert(key);
            }
        }
        for key in delta.inserted() {
            if let Some(parent) = index.parents.get(key)
                && !inserted.contains(parent)
            {
                dirty.insert(*parent);
            }
        }

        let mut created = 0_u64;
        for key in dirty {
            let Some(node) = index.nodes.get(&key).copied() else {
                continue;
            };
            match node {
                SnapshotNode::Element(element) => self.sync_element(
                    snapshot,
                    viewport,
                    env,
                    paths,
                    motion,
                    &index,
                    &cascade_env,
                    key,
                    element,
                    &mut invalidated,
                    &mut created,
                    &mut styles_resolved,
                )?,
                SnapshotNode::Text(_) => self.sync_text(key, &mut invalidated)?,
            }
        }
        if self.cascade.is_active() || was_cascade_active {
            styles_resolved += self.refresh_all_top_down(
                snapshot,
                viewport,
                env,
                paths,
                motion,
                &cascade_env,
                &mut invalidated,
            )?;
        }
        if !invalidated.is_empty() || created > 0 || viewport_size_changed {
            self.target_layout_dirty = true;
            compute_layout(&mut self.tree, self.root, viewport, shaper)?;
        }
        self.last_style_dirty_nodes.clear();
        self.last_layout_was_full = true;
        self.any_presence_nodes = self.cascade.has_any_presence();
        self.size_conditions =
            self.cascade.has_any_container_queries() || !self.measures.is_empty();
        self.record_inputs(snapshot, env, paths);
        Ok(Some((invalidated.len() as u64, styles_resolved)))
    }

    /// 把脏元素的节点骨架与子序写回 Taffy 树（完整样式与文本上下文由随后的 `refresh_all_top_down` 统一写入）。
    #[allow(clippy::too_many_arguments)]
    fn sync_element(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        motion: &Motion,
        index: &SnapshotIndex<'_>,
        cascade_env: &Environment,
        key: PresentationKey,
        element: &SnapshotElement,
        invalidated: &mut HashSet<TaffyNodeId>,
        created: &mut u64,
        styles_resolved: &mut u64,
    ) -> Result<(), SceneError> {
        let _ = motion;
        let tnode = self.nodes[&key];
        let text_style = TextStyle::DEFAULT;
        let mut children = Vec::with_capacity(element.child_count() + 2);
        if let Some(before_node) = self.pseudo_box_node(tnode, PseudoSlot::Before) {
            children.push(before_node);
        }
        for (idx, child) in element.children().enumerate() {
            let child_key = child.key();
            let child_node = match self.nodes.get(&child_key) {
                Some(&node) => {
                    if let Some(meta) = self.meta.get_mut(&node) {
                        meta.logical_parent = Some(key);
                        meta.child_index = idx;
                    }
                    node
                }
                None => self.create_node(
                    snapshot,
                    viewport,
                    env,
                    paths,
                    index,
                    cascade_env,
                    child,
                    idx,
                    text_style,
                    invalidated,
                    created,
                    styles_resolved,
                )?,
            };
            if matches!(child, SnapshotNode::Element(element) if is_overlay_element(element)) {
                // overlay 子树的坐标由放置决定，不属于父级的 Taffy 流。
                continue;
            }
            children.push(child_node);
        }
        if let Some(after_node) = self.pseudo_box_node(tnode, PseudoSlot::After) {
            children.push(after_node);
        }
        let current = self.tree.children(tnode).map_err(layout_error)?;
        if current != children {
            self.tree
                .set_children(tnode, &children)
                .map_err(layout_error)?;
            invalidate(&self.tree, self.root, tnode, invalidated);
        }
        let new_keys: Vec<PresentationKey> = element.children().map(SnapshotNode::key).collect();
        self.meta
            .get_mut(&tnode)
            .expect("a retained element node")
            .child_keys = new_keys;
        Ok(())
    }

    fn sync_text(
        &mut self,
        key: PresentationKey,
        invalidated: &mut HashSet<TaffyNodeId>,
    ) -> Result<(), SceneError> {
        let Some(&node) = self.nodes.get(&key) else {
            return Ok(());
        };
        let Some(desired) = self.meta.get(&node).and_then(|meta| meta.text.clone()) else {
            return Ok(());
        };
        let current = self.tree.get_node_context(node);
        let equal = current
            .is_some_and(|context| context.text == desired.text && context.style == desired.style);
        if equal {
            return Ok(());
        }
        self.tree
            .set_node_context(node, Some(desired))
            .map_err(layout_error)?;
        invalidate(&self.tree, self.root, node, invalidated);
        Ok(())
    }

    /// 从新快照重新创建一个插入子树；每个新节点计入重算数。
    ///
    /// 当 `self.cascade.is_active()` 为真时仅构建 Taffy 骨架与基础元数据，
    /// 把样式解析推迟到随后的自顶向下全树刷新，避免子元素先于父元素求值时读到空 `parent_computed`。
    #[allow(clippy::too_many_arguments)]
    fn create_node(
        &mut self,
        snapshot: &PresentationSnapshot,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
        index: &SnapshotIndex<'_>,
        cascade_env: &Environment,
        node: &SnapshotNode,
        child_index: usize,
        parent_text: TextStyle,
        invalidated: &mut HashSet<TaffyNodeId>,
        created: &mut u64,
        styles_resolved: &mut u64,
    ) -> Result<TaffyNodeId, SceneError> {
        let skeleton = self.cascade.is_active();
        let viewport_size = SizeContext::viewport(viewport.width(), viewport.height());
        match node {
            SnapshotNode::Element(element) => {
                let (intrinsic, style, child_text_style, display_text, full_layout, size) =
                    if skeleton {
                        let intrinsic = Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                            SceneError::UnsupportedTag {
                                node: element.id(),
                                tag: element.tag(),
                            }
                        })?;
                        (
                            intrinsic,
                            Style::DEFAULT,
                            TextStyle::DEFAULT,
                            (intrinsic == Intrinsic::TextInput)
                                .then(|| TextContext::new(String::new(), TextStyle::DEFAULT)),
                            None,
                            viewport_size,
                        )
                    } else {
                        let size = self.size_context_for(index, element.key(), viewport);
                        let parent_computed = index
                            .parent(element.key())
                            .and_then(|pk| self.cascade.computed(pk));
                        let layout = element_layout(
                            snapshot,
                            env,
                            paths,
                            element,
                            size,
                            &self.cascade,
                            cascade_env,
                            parent_computed,
                            self.tree.calcs_mut(),
                            None,
                        )?;
                        *styles_resolved += 1;
                        let intrinsic = layout.intrinsic;
                        let style = layout.style.clone();
                        let child_text_style = layout.resolved.text_style();
                        let display_text = layout.display_text.clone();
                        (
                            intrinsic,
                            style,
                            child_text_style,
                            display_text,
                            Some(layout),
                            size,
                        )
                    };
                let made = match intrinsic {
                    Intrinsic::TextInput => {
                        let context = display_text
                            .unwrap_or_else(|| TextContext::new(String::new(), child_text_style));
                        self.tree
                            .new_leaf_with_context(style, context)
                            .map_err(layout_error)?
                    }
                    Intrinsic::Icon | Intrinsic::Image => {
                        self.tree.new_leaf(style).map_err(layout_error)?
                    }
                    Intrinsic::Button
                    | Intrinsic::Checkbox
                    | Intrinsic::Text
                    | Intrinsic::View
                    | Intrinsic::Form
                    | Intrinsic::Overlay => {
                        let mut children = Vec::with_capacity(element.child_count());
                        for (c_idx, child) in element.children().enumerate() {
                            let made = self.create_node(
                                snapshot,
                                viewport,
                                env,
                                paths,
                                index,
                                cascade_env,
                                child,
                                c_idx,
                                child_text_style,
                                invalidated,
                                created,
                                styles_resolved,
                            )?;
                            if matches!(child, SnapshotNode::Element(el) if is_overlay_element(el))
                            {
                                continue;
                            }
                            children.push(made);
                        }
                        self.tree
                            .new_with_children(style, &children)
                            .map_err(layout_error)?
                    }
                };
                *created += 1;
                if intrinsic != Intrinsic::Overlay {
                    invalidated.insert(made);
                }
                let key = element.key();
                if intrinsic == Intrinsic::Overlay {
                    self.overlays.push(OverlayRoot { key, node: made });
                }
                let child_keys: Vec<PresentationKey> =
                    element.children().map(SnapshotNode::key).collect();
                let meta = match full_layout {
                    Some(layout) => {
                        if layout.order != 0 {
                            self.tree
                                .set_order(made, layout.order)
                                .map_err(layout_error)?;
                        }
                        let (fixed_cb, abs_cb, contain) = layout.resolved.layout_containment_key();
                        if abs_cb || !contain.is_none() {
                            self.tree
                                .set_layout_roles(made, fixed_cb, abs_cb, contain)
                                .map_err(layout_error)?;
                        }
                        let text = layout.display_text;
                        NodeMeta {
                            kind: Kind::Element(element.id()),
                            snapshot_key: Some(key),
                            intrinsic: Some(layout.intrinsic),
                            style: Some(layout.style.clone()),
                            order: layout.order,
                            text: text.clone(),
                            resolved: Some(layout.resolved),
                            cascade_transform: layout.cascade_transform.clone(),
                            paint_visuals: layout.paint_visuals.clone(),
                            computed: layout.cascade_computed.as_ref().map(|(c, _)| Arc::clone(c)),
                            target_computed: None,
                            target_style: Some(layout.style),
                            pre_gutter_box: layout.pre_gutter_box,
                            target_order: layout.order,
                            target_text: text,
                            target_resolved: Some(layout.resolved),
                            target_cascade_transform: layout.cascade_transform,
                            target_paint_visuals: layout.paint_visuals,
                            written_explicit: layout.written_explicit,
                            intrinsic_aspect_ratio: layout.intrinsic_aspect_ratio,
                            owner_logical_align: layout.owner_logical_align,
                            logical_parent: index.parent(key),
                            child_index,
                            icon: layout.icon,
                            image: layout.image,
                            cursor: layout.cursor,
                            cursor_control: layout.cursor_control,
                            slide: layout.slide,
                            hit_transparent: layout.hit_transparent,
                            child_keys,
                            size_context: size,
                        }
                    }
                    None => NodeMeta::element_skeleton(
                        element.id(),
                        key,
                        intrinsic,
                        index.parent(key),
                        child_index,
                        child_keys,
                        size,
                    ),
                };
                self.nodes.insert(key, made);
                match intrinsic {
                    Intrinsic::Icon => {
                        self.icon_nodes.insert(made);
                    }
                    Intrinsic::Image => {
                        self.image_nodes.insert(made);
                    }
                    _ => {}
                }
                self.meta.insert(made, meta);
                Ok(made)
            }
            SnapshotNode::Text(text) => {
                let context = TextContext::new(
                    text.text().to_owned(),
                    if skeleton {
                        TextStyle::DEFAULT
                    } else {
                        parent_text
                    },
                );
                let made = self
                    .tree
                    .new_leaf_with_context(text_leaf_style(), context.clone())
                    .map_err(layout_error)?;
                *created += 1;
                invalidated.insert(made);
                let key = text.key();
                self.nodes.insert(key, made);
                self.meta.insert(
                    made,
                    NodeMeta::text_leaf(context, index.parent(key), child_index, viewport_size),
                );
                Ok(made)
            }
        }
    }
}

/// overlay 根到 Taffy 节点的查询；放置与层叠排序只按已提交身份查找。
impl RetainedLayout {
    pub(super) fn element_node(&self, id: NodeId) -> Option<TaffyNodeId> {
        self.nodes.get(&id.presentation_key()).copied()
    }

    /// 节点在目标态样式下是否建立 `position: fixed` 包含块。
    pub(super) fn node_target_establishes_fixed_cb(&self, node: TaffyNodeId) -> bool {
        self.meta
            .get(&node)
            .and_then(|meta| meta.target_resolved.or(meta.resolved))
            .is_some_and(ResolvedStyle::establishes_fixed_cb)
    }

    /// 清空全部 L2 目标布局缓存（页面与独立浮层）。
    #[cfg_attr(not(feature = "motion"), allow(dead_code))]
    pub(super) fn clear_target_layout_cache(&mut self) {
        self.target_layout_rects.clear();
        self.target_bases.clear();
        self.target_hoisted.clear();
        self.target_overlay_rects.clear();
    }

    /// 判断保留布局树中的 `CalcArena` 是否已超出紧凑回收阈值。
    pub(super) fn calc_arena_oversized(&self) -> bool {
        self.tree.calc_arena_len() > 4096
            && self.tree.calc_arena_len() > self.nodes.len().saturating_mul(4)
    }

    /// 紧凑回收后的硬安全上限（仅当活跃条目本身极端庞大时回退全量重建）。
    pub(super) fn calc_arena_hard_oversized(&self) -> bool {
        self.tree.calc_arena_len() > 65_536
            && self.tree.calc_arena_len() > self.nodes.len().saturating_mul(16)
    }

    /// 在线紧凑回收 `CalcArena`，同步重映射 `tree` 与 `meta` 中所有活跃 `Style` / `PreGutterBox` 句柄。
    pub(super) fn compact_calc_arena(&mut self) {
        let meta = &mut self.meta;
        self.tree.compact_calc_arena(|old, new| {
            for entry in meta.values_mut() {
                if let Some(style) = entry.style.as_mut() {
                    old.remap_style(new, style);
                }
                if let Some(target_style) = entry.target_style.as_mut() {
                    old.remap_style(new, target_style);
                }
                if let Some(pgb) = entry.pre_gutter_box.as_mut() {
                    old.remap_lp(new, &mut pgb.pad_l);
                    old.remap_lp(new, &mut pgb.pad_r);
                    old.remap_dim(new, &mut pgb.width);
                    old.remap_lpa(new, &mut pgb.min_width);
                    old.remap_lpa(new, &mut pgb.max_width);
                }
            }
        });
    }

    /// 一个元素样式解析时的尺寸环境。
    ///
    /// 视口尺寸总是当前构建的输入；container 尺寸取上次测量的最近合格
    /// 祖先。元素不是尺寸条件带来的重新解析时，`measures` 与样式一致。
    pub(super) fn size_context_for(
        &self,
        index: &SnapshotIndex<'_>,
        key: PresentationKey,
        viewport: Viewport,
    ) -> SizeContext {
        super::conditions::size_context(
            &self.nodes,
            &self.meta,
            index,
            key,
            viewport,
            &self.measures,
        )
    }
}

/// 从 `node` 沿父链标记失效节点；合成根不计入重算数。
pub(super) fn invalidate(
    tree: &CalcTaffyTree<TextContext>,
    root: TaffyNodeId,
    node: TaffyNodeId,
    invalidated: &mut HashSet<TaffyNodeId>,
) {
    let mut current = Some(node);
    while let Some(node) = current {
        if node == root {
            break;
        }
        invalidated.insert(node);
        current = tree.parent(node);
    }
}

#[cfg(test)]
#[path = "retained_registry_tests.rs"]
mod registry_tests;
