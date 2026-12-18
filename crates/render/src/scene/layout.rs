//! 场景发射：从保留布局读取 Taffy 几何，产出元素、装饰、行带与视口索引。
//!
//! 发射始终覆盖全部已提交元素，与本次构建走了全量还是保留路径无关；
//! 命中、caret、UIA 边界与显露都读取同一份完整场景。
//!
//! 每个可见元素同时产出一份内容坐标的绘制载荷（[`PaintElement`]）。场景几何
//! 是内容坐标减去祖先滚动偏移；绘制载荷保持未平移坐标，每个条目另带这一帧的
//! 平移与裁剪，滚动只改变绘制时应用的平移，因此未变化的元素不会因为滚动而
//! 重写记录（ADR-0010 / ADR-0042 / ADR-0048）。
//!
//! 滚动容器逐层应用自己的偏移并裁剪到 padding box；后代元素的 `clip` 是
//! 祖先裁剪与这些 padding box 的交集。命中、脏矩形与辅助功能边界都读取
//! 同一份裁剪结果。intrinsic overlay 在页面内容之后独立放置，子树裁剪是
//! 视口与最终矩形的交集，并在放置后补算子树内的滚动容器。

use std::collections::HashMap;

use taffy::NodeId as TaffyNodeId;
use taffy::Size as TaffySize;
use taffy::prelude::AvailableSpace;
use taffy::prelude::Layout as TaffyLayout;
use taffy::style::{ExpandedLengthPercentageAuto, LengthPercentageAuto};
use zenui_presentation::{NodeId, PresentationDelta, PresentationSnapshot, SnapshotElement};
use zenui_style::Cursor;
use zenui_style::vocabulary::access_key_matches;

use crate::SceneError;
use crate::icon::IconElement;
use crate::image::ImageElement;
use crate::layout::geometry::{Point, Rect, Viewport, intersects, viewport_intersects};
use crate::layout::{content_box, content_box_rect, layout_error, measure_leaf};
use crate::text::{CharRange, ShapedText, TextShaper};

use super::build::Kind;
use super::interaction::{InteractionPaths, SceneEnv, hovered_self, pressed_self};
use super::motion::{Motion, PaintMatrix};
use super::overlay::{
    AnchorGeometry, OverlayFrame, OverlaySpec, ResolvedPlacement, anchor_visible, place,
};
use super::pseudo::{effective_input_text_style, emit_pseudo_node};
use super::retained::{RetainedLayout, count_nodes};
use super::scroll::{
    ContainerPlan, DEFAULT_SCROLLBAR_WIDTH, ScrollAxis, ScrollContainer, ScrollOffset, ScrollPlan,
};
use super::stacking::{LiftedRoot, PendingOverlay, SceneLayer, Stacking, paint_children};
use super::style::{Intrinsic, visual};
use super::style_interp::{
    content_clip, content_clip_for_box, expand_for_text_overflow_effects, paint_bounds,
    placeholder_text_decorations, taffy_direction, text_decorations, translated_rect,
    translated_runs,
};
use super::{
    CaretStop, Decoration, DecorationKind, LayoutStats, PaintElement, PaintEntry, PaintKey, Scene,
    SceneCache, SceneElement, SceneKey, SceneRowBand, TextRun, display_text, next_scene_id,
    value_index,
};

/// 一个文本输入的已整形显示状态，供 run 与装饰共用。
///
/// `origin` 是内容坐标下的内容盒原点；发射时只整形一次，场景坐标由内容
/// 坐标统一平移得到。
struct EditView<'a> {
    element: &'a SnapshotElement,
    preedit: Option<CharRange>,
    composition: Option<(usize, usize)>,
    /// 显示的是占位符：它不属于值，caret 固定在值 0。
    placeholder: bool,
    shaped: ShapedText,
    origin: Point,
}

struct Emitter<'a> {
    /// overlay 放置会重排断开的子树，因此发射阶段持有可变布局。
    layout: &'a mut RetainedLayout,
    /// 本帧的 paint 过渡与 overlay 进出场状态。
    motion: &'a mut Motion,
    /// 发射前的滚动计划；overlay 放置后按最终布局补算其子树。
    plan: ScrollPlan,
    snapshot: &'a PresentationSnapshot,
    env: &'a SceneEnv,
    paths: &'a InteractionPaths,
    viewport: Viewport,
    elements: HashMap<NodeId, &'a SnapshotElement>,
    /// 绝对定位节点 → 它的包含块；Taffy 把这些节点的 `location` 记为相对
    /// 包含块，而不是声明父节点。
    bases: HashMap<TaffyNodeId, TaffyNodeId>,
    /// 以视口为 `position: fixed` 初始包含块的布局根集合（页面合成根与每个独立测量的 intrinsic overlay 根）。
    viewport_icb_roots: std::collections::HashSet<TaffyNodeId>,
    /// 已发射节点的边框盒原点（场景坐标与内容坐标），按 Taffy 节点索引。
    ///
    /// 包含块总是已发射的祖先，因此绝对定位节点取基址时它已在表里。滚动
    /// 容器的场景原点是内容已平移的原点，绝对定位后代因此随内容滚动。
    origins: HashMap<TaffyNodeId, (Point, Point)>,
    /// 同级 z 排序与 overlay 根提升；页面内容发射完后取出 overlay 栈。
    stacking: Stacking,
}

impl SceneCache {
    /// 构建一份场景：选择全量或保留布局，再发射完整结果。
    pub(super) fn build_scene(
        &mut self,
        snapshot: &PresentationSnapshot,
        delta: Option<&PresentationDelta>,
        viewport: Viewport,
        env: &SceneEnv,
        paths: &InteractionPaths,
    ) -> Result<Scene, SceneError> {
        // 先解析调色板再动保留布局：缺失颜色 token 是构建期错误，不能留下
        // 已部分更新的缓存状态。
        let palette = crate::gpu::RenderPalette::from_theme(env.theme()).map_err(|missing| {
            SceneError::MissingThemeToken {
                token: missing.token(),
            }
        })?;
        let stats = self.build_layout(snapshot, delta, viewport, env, paths)?;
        // overlay 放置会重排断开的 overlay 子树，因此发射阶段需要可变布局；
        // 无论成功或失败都把保留状态放回缓存，下一次构建仍能复用页面布局。
        let mut layout = self.layout.take().expect("a layout state after building");
        // container 尺寸条件需要先测量容器内容盒，再对受影响子树做第二次
        // 布局；没有 container 条件时这一步是空操作。若条件重算在中途失败，
        // 部分节点已写入新样式但尚未完成二次 `compute_layout`，必须保持
        // `self.layout = None` 丢弃半更新缓存。
        let (conditional_nodes, conditional_styles) =
            layout.resolve_size_conditions(snapshot, viewport, env, paths, &mut self.shaper)?;
        let result = emit(
            &mut layout,
            &mut self.motion,
            snapshot,
            viewport,
            env,
            paths,
            &mut self.shaper,
            stats.plus_nodes(conditional_nodes, conditional_styles),
            palette,
        );
        self.layout = Some(layout);
        result
    }
}

#[allow(clippy::too_many_arguments)]
fn emit(
    layout: &mut RetainedLayout,
    motion: &mut Motion,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    stats: LayoutStats,
    palette: crate::gpu::RenderPalette,
) -> Result<Scene, SceneError> {
    let bases = super::scroll::hoisted_bases(layout)?;
    // 滚动计划只读页面布局；intrinsic overlay 子树与页面根断开，稍后按
    // 放置后的几何单独补算。
    let plan = super::scroll::plan(layout, viewport, env, &bases, shaper);
    // Taffy 把尺寸对齐到整像素；内容范围仍报告 viewport 的精确逻辑宽度，
    // 并把高度夹到不低于 viewport，保持公开不变式。
    let content_extent = Rect::new(0.0, 0.0, viewport.width(), plan.root_content_height);
    let max_scroll_offset = plan.root_max;
    let scroll_offset = plan.root_offset;
    let viewport_rect = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    let mut scene = Scene {
        id: next_scene_id(),
        key: SceneKey::new(
            snapshot.revision(),
            env.env_generation(),
            paths.generation(),
        ),
        palette,
        viewport,
        direction: env.direction(),
        content_extent,
        scroll_offset,
        max_scroll_offset,
        scroll_containers: Vec::new(),
        scrollbars: Vec::new(),
        elements: Vec::new(),
        pseudo_elements: Vec::new(),
        visible: Vec::new(),
        paint: Vec::new(),
        row_bands: Vec::new(),
        decorations: Vec::new(),
        caret_visible: true,
        layout_stats: stats,
        animating: false,
        frame_delay: None,
        exiting_overlay_roots: Vec::new(),
        entered_overlay_roots: Vec::new(),
        exited_overlay_roots: Vec::new(),
        hidden_overlay_nodes: std::collections::HashSet::new(),
    };
    // 窗口根本身是一个隐式垂直滚动容器：padding box 是视口，水平轴裁剪
    // 但不可滚动（整页水平滚动不在当前契约内）。
    scene.scroll_containers.push(ScrollContainer::new(
        None,
        viewport_rect,
        viewport_rect,
        viewport.width(),
        plan.root_content_height,
        ScrollOffset::new(0, scroll_offset),
        ScrollOffset::new(0, max_scroll_offset),
        zenui_style::Overflow::Hidden,
        zenui_style::Overflow::Auto,
        DEFAULT_SCROLLBAR_WIDTH,
        SceneLayer::Content,
    ));
    if let Some(bar) = super::scroll::scrollbar_for(
        viewport_rect,
        None,
        ScrollAxis::Vertical,
        scroll_offset,
        max_scroll_offset,
        plan.root_content_height,
        env.direction(),
        DEFAULT_SCROLLBAR_WIDTH,
        false,
        viewport_rect,
    ) {
        scene.scrollbars.push(bar);
    }
    // 平移发生在布局之后：内容坐标不变，所有 emitted 几何共享同一偏移。
    let origin = Point::new(0.0, 0.0 - scroll_offset as f32);
    let root = layout.root;
    let stacking = Stacking::new(snapshot, env, layout)?;
    motion.begin(env, &stacking.intrinsic_roots(), layout);
    let mut emitter = Emitter {
        layout,
        motion,
        plan,
        snapshot,
        env,
        paths,
        viewport,
        elements: snapshot
            .elements()
            .map(|element| (element.id(), element))
            .collect(),
        bases,
        viewport_icb_roots: std::collections::HashSet::from([root]),
        origins: HashMap::new(),
        stacking,
    };
    emitter.emit_node(
        root,
        origin,
        Point::ZERO,
        None,
        viewport_rect,
        viewport_rect,
        Cursor::Default,
        false,
        PaintMatrix::IDENTITY,
        1.0,
        None,
        shaper,
        &mut scene,
        SceneLayer::Content,
    )?;
    // overlay 层在页面内容之后发射：绘制覆盖内容，反向命中先于内容。
    // 单元树按 z-index 与快照逻辑顺序排序，intrinsic overlay 的嵌套子项
    // 排在父项之后；环境标记的页面根按 B02 语义保持为单个单元。
    let pending: HashMap<NodeId, PendingOverlay> = emitter
        .stacking
        .take_pending()
        .into_iter()
        .map(|overlay| (overlay.id, overlay))
        .collect();
    let mut overlay_nodes = 0_u64;
    let units = emitter.stacking.take_units();
    for unit in units {
        emitter.emit_unit(unit, &pending, shaper, &mut scene, &mut overlay_nodes)?;
    }
    // 关闭的 overlay 子树没有发射；保留它们的身份，供锚点事实区分隐藏与
    // 不存在。它们不进入元素、命中或辅助功能树。
    scene.hidden_overlay_nodes = emitter.stacking.take_hidden();
    scene.layout_stats = scene.layout_stats.with_overlay_nodes(overlay_nodes);
    // 退出记录来自本帧仍打开的 overlay 绘制记录；先保留再追加退出条目，
    // 退出条目只有绘制载荷，不进入元素、命中或辅助功能树。
    motion.retain(&scene, layout);
    motion.append_exits(&mut scene);
    motion.finish(&mut scene);
    if !snapshot.row_bands().is_empty() {
        // 行带视口从顶端 spacer 的实际布局祖先链解析：绝对定位节点按包含块
        // 发射，祖先链与结构树可能不同，布局链才是裁剪与平移的真实来源。
        let mut element_index = HashMap::new();
        for (index, element) in scene.elements.iter().enumerate() {
            element_index.insert(element.id(), index);
        }
        for band in snapshot.row_bands() {
            let Some(&index) = element_index.get(&band.top()) else {
                // 位于关闭的 overlay 或 `display: none` 子树内的窗口化行带不发射几何，
                // 正常跳过而不报错。
                if scene.hidden_overlay_nodes.contains(&band.top())
                    || layout.is_in_display_none_subtree(band.top())
                {
                    continue;
                }
                return Err(SceneError::Layout {
                    message: String::from("a row band lost its top spacer"),
                });
            };
            let element = &scene.elements[index];
            let viewport = band_viewport(&scene, &element_index, element);
            let content_top = element.content_rect().y;
            scene.row_bands.push(SceneRowBand {
                key: band.key(),
                container: viewport.container,
                top: content_top,
                local_top: content_top - viewport.top,
                row_height: band.row_height().resolve(element.resolved.font_size()),
                first_row: band.first_row(),
                total_rows: band.total_rows(),
                viewport_height: viewport.height,
                offset: viewport.offset,
            });
        }
    }
    Ok(scene)
}

/// 行带所属视口的已解析几何；坐标都是未平移的内容坐标。
struct BandViewport {
    /// 最近的垂直裁剪祖先元素；`None` 是窗口根。
    container: Option<NodeId>,
    /// 视口（padding box）顶端在内容坐标中的位置。
    top: f32,
    /// 视口高度；窗口公式的可见高度。
    height: f32,
    /// 该容器已应用的垂直偏移；窗口根是整页偏移。
    offset: i32,
}

/// 从行带顶端 spacer 的实际布局祖先链解析视口。
///
/// 第一个在垂直轴上裁剪（`overflow` 非 `visible`）的祖先是视口；没有这样一个
/// 祖先时是窗口根。`hidden` 容器不消费用户滚动，偏移因此恒为零，但它的
/// padding box 仍是行带的可见范围。
fn band_viewport(
    scene: &Scene,
    element_index: &HashMap<NodeId, usize>,
    spacer: &SceneElement,
) -> BandViewport {
    let mut parent = spacer.parent();
    while let Some(id) = parent {
        let Some(&index) = element_index.get(&id) else {
            break;
        };
        let element = &scene.elements[index];
        if element.resolved_style().effective_overflow_y().clips() {
            let content = element.content_rect();
            if let Some(container) = scene.scroll_container(Some(id)) {
                // padding box 在场景坐标中报告；减掉祖先平移得到内容坐标，
                // 与行带顶端统一坐标系。可滚动容器的 padding box 可能与边框盒不同。
                let translation = element.rect().y - content.y;
                let padding = container.padding_box();
                return BandViewport {
                    container: Some(id),
                    top: padding.y - translation,
                    height: padding.height,
                    offset: container.offset().y(),
                };
            }
            return BandViewport {
                container: Some(id),
                top: content.y,
                height: content.height,
                offset: 0,
            };
        }
        parent = element.parent();
    }
    BandViewport {
        container: None,
        top: 0.0,
        height: scene.viewport().height(),
        offset: scene.scroll_offset(),
    }
}

impl Emitter<'_> {
    /// 发射一个节点；`origin` 是场景坐标原点（含祖先滚动平移），
    /// `content_origin` 是同一节点的未平移内容坐标原点，`clip` 是这一级
    /// 实际生效的裁剪。
    ///
    /// 对绝对定位节点，两个原点已经是包含块的边框盒原点：Taffy 把这类节点的
    /// `location` 记为相对包含块，而不是声明父节点。
    #[allow(clippy::too_many_arguments)]
    fn emit_node(
        &mut self,
        node: TaffyNodeId,
        origin: Point,
        content_origin: Point,
        parent: Option<NodeId>,
        clip: Rect,
        paint_clip: Rect,
        inherited_cursor: Cursor,
        inherited_disabled: bool,
        ancestor: PaintMatrix,
        enter_opacity: f32,
        transform_origin: Option<Point>,
        shaper: &mut TextShaper,
        scene: &mut Scene,
        layer: SceneLayer,
    ) -> Result<(), SceneError> {
        let layout = self.layout.tree.layout(node).map_err(layout_error)?;
        let rect = Rect::new(
            origin.x + layout.location.x,
            origin.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        let content_rect = Rect::new(
            content_origin.x + layout.location.x,
            content_origin.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        let border_origin = Point::new(rect.x, rect.y);
        let content_border_origin = Point::new(content_rect.x, content_rect.y);
        if node == self.layout.root {
            // 合成根不是元素；它的绝对定位子节点仍以它为包含块。
            self.origins.insert(
                node,
                (
                    Point::new(origin.x, origin.y),
                    Point::new(content_origin.x, content_origin.y),
                ),
            );
            for child in paint_children(self.layout, node)? {
                self.emit_child(
                    child,
                    border_origin,
                    content_border_origin,
                    parent,
                    clip,
                    paint_clip,
                    inherited_cursor,
                    inherited_disabled,
                    ancestor,
                    enter_opacity,
                    shaper,
                    scene,
                    layer,
                )?;
            }
            return Ok(());
        }
        let meta = self
            .layout
            .meta
            .get(&node)
            .ok_or_else(|| SceneError::Layout {
                message: String::from("a laid-out node has no retained metadata"),
            })?;
        let id = match meta.kind {
            Kind::Element(id) => id,
            Kind::Pseudo(owner_id, slot) => {
                return emit_pseudo_node(
                    self.layout,
                    self.motion,
                    self.env,
                    self.viewport,
                    node,
                    owner_id,
                    slot,
                    origin,
                    content_origin,
                    clip,
                    paint_clip,
                    inherited_disabled,
                    ancestor,
                    enter_opacity,
                    shaper,
                    scene,
                    layer,
                );
            }
            Kind::Text => return Ok(()),
        };
        // `display: none` 节点不参与布局、绘制、命中与辅助功能树，整棵子树直接跳过。
        if meta
            .style
            .as_ref()
            .is_some_and(|s| s.display == taffy::prelude::Display::None)
        {
            return Ok(());
        }
        let element = self
            .elements
            .get(&id)
            .copied()
            .ok_or_else(|| SceneError::Layout {
                message: String::from("the snapshot lost a laid-out element"),
            })?;
        let target_style = meta.resolved.ok_or_else(|| SceneError::Layout {
            message: String::from("a laid-out element has no resolved style"),
        })?;
        let icon_shape = meta.icon.clone();
        let declared_cursor = meta.cursor;
        let cursor_control = meta.cursor_control;
        let slide = meta.slide;
        let cascade_transform = meta.cascade_transform.clone();
        let paint_visuals = meta.paint_visuals.clone();
        let transform_ref_box =
            super::paint_visuals::transform_reference_box(rect, layout, paint_visuals.as_deref());
        // 中间帧只替换绘制值；`meta.resolved` 保留目标值，下一次构建继续与
        // 目标比较。进入中的 overlay 把整体透明度乘到自身与全部后代。
        let (mut resolved, sampled_transform) = self.motion.style(
            id,
            rect,
            transform_ref_box,
            target_style,
            cascade_transform,
            self.env,
        );
        if enter_opacity < 1.0 {
            resolved = resolved.with_opacity(resolved.opacity() * enter_opacity);
        }
        let container = self.plan.container(node);
        let own_offset = container.map_or(ScrollOffset::ZERO, |plan| plan.offset);
        // 元素自身的平移只来自祖先滚动；它自己的偏移只作用于子内容。
        // 子内容的场景原点是自己的边框盒原点再减去自己的滚动偏移；内容
        // 坐标原点保持不变，因此平移只影响绘制与命中，不改变布局与记录。
        let translation = Point::new(
            border_origin.x - content_border_origin.x,
            border_origin.y - content_border_origin.y,
        );
        let content_scene_origin = Point::new(
            border_origin.x - own_offset.x() as f32,
            border_origin.y - own_offset.y() as f32,
        );
        self.origins
            .insert(node, (content_scene_origin, content_border_origin));
        let content_clip = content_clip(rect, layout, resolved, clip);
        // 先于文本与 `TextInput` 整形求值本节点的世界绘制变换，使被平移入视口的元素不因原布局盒离屏而漏整形。
        let transform_origin = transform_origin.unwrap_or_else(|| {
            super::paint_visuals::compute_transform_origin(
                transform_ref_box,
                paint_visuals.as_deref(),
            )
        });
        let mut own = sampled_transform.to_matrix(transform_ref_box, transform_origin);
        // 循环动画叠加在声明变换之外：先应用元素自己的缩放/旋转，再绕同一
        // 原点追加循环旋转；脉冲只乘元素自身不透明度。两者都只改绘制载荷，
        // 矩形、裁剪、命中与辅助功能边界读取稳定几何。
        if let Some(frame) = self.motion.loop_frame(resolved, self.env) {
            if let Some(rotation) = frame.rotation {
                own = own.then(PaintMatrix::from_transform(rotation, transform_origin));
            }
            resolved = resolved.with_opacity(resolved.opacity() * frame.opacity);
        }
        // `slide-from` 只改绘制：进入中的 overlay 让标记子树从声明边滑入，
        // 稳定矩形、命中与辅助功能边界仍读最终几何。偏移同时记入动画状态，
        // 退出保留据此让同一子树滑出。
        if let Some(side) = slide {
            let offset = side.offset(rect, resolved.direction());
            self.motion.record_slide(id, offset);
            if enter_opacity < 1.0 {
                let reveal = 1.0 - enter_opacity;
                own = PaintMatrix::translate(offset.x * reveal, offset.y * reveal).then(own);
            }
        }
        let has_transform = !ancestor.is_identity() || !own.is_identity();
        let world = ancestor
            .then(own)
            .then(PaintMatrix::translate(translation.x, translation.y));
        // 带变换的裁剪容器必须在世界绘制坐标下求值自身 padding box，避免把变换后的后代拿去与
        // 未变换布局坐标里的 `content_clip` 比较而错误剔除或裁掉内容。
        let content_paint_clip = if has_transform {
            let content_padding_box = Rect::new(
                content_rect.x + layout.border.left,
                content_rect.y + layout.border.top,
                (content_rect.width - layout.border.left - layout.border.right).max(0.0),
                (content_rect.height - layout.border.top - layout.border.bottom).max(0.0),
            );
            content_clip_for_box(world.map_rect(content_padding_box), resolved, paint_clip)
        } else if paint_clip == clip {
            content_clip
        } else {
            super::style_interp::content_clip(rect, layout, resolved, paint_clip)
        };
        let css_visible = resolved.is_css_visible();
        let children = self.layout.tree.children(node).map_err(layout_error)?;
        // 文本 run 直接以内容坐标整形：滚动偏移不参与 shaping，也不进入记录。
        // `visibility: hidden | collapse` 不绘制自身文本，跳过冗余整形。
        let mut content_runs: Vec<TextRun> = Vec::new();
        let mut content_decorations: Vec<(DecorationKind, Rect)> = Vec::new();
        // Alt 助记符只画元素自己直接文本里的第一次命中；嵌套元素的文本由
        // 它自己的发射循环负责。char 范围来自与字形相同的整形结果。
        let access_key = self
            .env
            .access_keys_visible()
            .then(|| element.access_key())
            .flatten();
        let mut access_key_underlined = false;
        if css_visible {
            for child in &children {
                if self.layout.meta.get(child).map(|meta| meta.kind) != Some(Kind::Text) {
                    continue;
                }
                let child_layout = self.layout.tree.layout(*child).map_err(layout_error)?;
                let child_rect = Rect::new(
                    content_scene_origin.x + child_layout.location.x,
                    content_scene_origin.y + child_layout.location.y,
                    child_layout.size.width,
                    child_layout.size.height,
                );
                let child_content = Rect::new(
                    content_rect.x + child_layout.location.x,
                    content_rect.y + child_layout.location.y,
                    child_layout.size.width,
                    child_layout.size.height,
                );
                let context = self.layout.tree.get_node_context(*child).ok_or_else(|| {
                    SceneError::Layout {
                        message: String::from("a text leaf has no content"),
                    }
                })?;
                let child_vis_rect = expand_for_text_overflow_effects(
                    child_rect,
                    paint_visuals.as_deref(),
                    context.style,
                    false,
                );
                let child_vis_content = expand_for_text_overflow_effects(
                    child_content,
                    paint_visuals.as_deref(),
                    context.style,
                    false,
                );
                let child_visible = if has_transform || content_paint_clip != content_clip {
                    intersects(child_vis_rect, content_clip)
                        || intersects(world.map_rect(child_vis_content), content_paint_clip)
                } else {
                    intersects(child_vis_rect, content_clip)
                };
                if !child_visible {
                    continue;
                }
                let shaped = shaper.shape(&context.text, child_content.width, context.style);
                let origin = Point::new(child_content.x, child_content.y);
                content_runs.extend(crate::text::runs(&shaped, origin));
                content_decorations.extend(text_decorations(
                    context.style,
                    paint_visuals.as_deref(),
                    &shaped,
                    origin,
                ));
                if !access_key_underlined
                    && let Some(declared) = access_key
                    && let Some(index) = context
                        .text
                        .chars()
                        .position(|candidate| access_key_matches(declared, candidate))
                {
                    let before = content_decorations.len();
                    for rect in shaped.selection(origin, CharRange::new(index, index + 1)) {
                        content_decorations.push((
                            DecorationKind::AccessKey,
                            Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
                        ));
                    }
                    access_key_underlined = content_decorations.len() > before;
                }
            }
        }

        let intrinsic =
            Intrinsic::from_tag(element.tag()).ok_or_else(|| SceneError::UnsupportedTag {
                node: id,
                tag: element.tag(),
            })?;
        let focused = self.snapshot.focus() == Some(id);
        let mut caret = None;
        let mut caret_stops = None;
        let mut word_ranges = None;
        let mut is_placeholder_text = false;
        if intrinsic == Intrinsic::TextInput && css_visible {
            let display = display_text(element);
            let input_text_style =
                effective_input_text_style(display.placeholder, resolved, paint_visuals.as_deref());
            let input_vis_rect = expand_for_text_overflow_effects(
                rect,
                paint_visuals.as_deref(),
                input_text_style,
                display.placeholder,
            );
            let input_vis_content = expand_for_text_overflow_effects(
                content_rect,
                paint_visuals.as_deref(),
                input_text_style,
                display.placeholder,
            );
            let input_visible = if has_transform || paint_clip != clip {
                intersects(input_vis_rect, clip)
                    || intersects(world.map_rect(input_vis_content), paint_clip)
            } else {
                intersects(input_vis_rect, clip)
            };
            if input_visible {
                let (content, width) = content_box(content_rect, layout);
                // 输入自己的滚动偏移只作用于它自己的内容：文本、caret、selection
                // 与 caret stops 在内容坐标里先平移，再随场景统一平移；元素背景
                // 与边框留在原处，裁剪是它自己的 padding box。
                let text_origin = Point::new(
                    content.x - own_offset.x() as f32,
                    content.y - own_offset.y() as f32,
                );
                is_placeholder_text = display.placeholder;
                let shaped = shaper.shape(&display.text, width, input_text_style);
                let view = EditView {
                    element,
                    preedit: display.preedit,
                    composition: display.composition,
                    placeholder: display.placeholder,
                    shaped,
                    origin: text_origin,
                };
                content_runs.extend(crate::text::runs(&view.shaped, view.origin));
                let ph_override = display
                    .placeholder
                    .then(|| {
                        paint_visuals
                            .as_deref()
                            .and_then(|v| v.placeholder_visual.as_ref())
                    })
                    .flatten();
                content_decorations.extend(placeholder_text_decorations(
                    input_text_style,
                    paint_visuals.as_deref(),
                    ph_override,
                    &view.shaped,
                    view.origin,
                ));
                add_edit_decorations(&view, focused, &mut content_decorations, &mut caret);
                caret_stops = Some(
                    view.shaped
                        .caret_stops(view.origin)
                        .into_iter()
                        .map(|(display_index, stop)| CaretStop {
                            value_index: if view.placeholder {
                                0
                            } else {
                                value_index(display_index, view.preedit, view.composition)
                            },
                            caret: stop,
                        })
                        .collect(),
                );
                if !view.placeholder {
                    // 词区间使用与整形相同的显示文本：preedit 偏移按同一映射
                    // 折回值空间，密码掩码保持逐字符对应。
                    let value_chars = element.text_value().unwrap_or_default().chars().count();
                    let mut ranges: Vec<(usize, usize)> = view
                        .shaped
                        .word_ranges()
                        .into_iter()
                        .map(|(start, end)| {
                            (
                                value_index(start, view.preedit, view.composition).min(value_chars),
                                value_index(end, view.preedit, view.composition).min(value_chars),
                            )
                        })
                        .filter(|(start, end)| start < end)
                        .collect();
                    ranges.sort_unstable();
                    ranges.dedup();
                    word_ranges = Some(ranges.into_boxed_slice());
                }
            }
        }

        let visual = visual(intrinsic, element);
        // 图标与图像按内容盒放置；`visibility: hidden | collapse` 省略自身视觉载荷。
        let content_icon = css_visible.then_some(icon_shape).flatten().map(|shape| {
            IconElement::new(
                shape,
                content_box_rect(content_rect, layout),
                resolved.mirrored(),
                resolved.icon_stroke(),
            )
        });
        let scene_icon = content_icon
            .as_ref()
            .map(|icon| icon.clone().translated(translation));
        let content_image = css_visible
            .then_some(meta.image.as_ref())
            .flatten()
            .map(|content| {
                ImageElement::new(
                    content,
                    content_box_rect(content_rect, layout),
                    resolved.object_fit(),
                    resolved.image_align_x(),
                    resolved.image_align_y(),
                    resolved.direction(),
                )
            });
        let scene_image = content_image
            .as_ref()
            .map(|image| image.clone().translated(translation));
        let hovered = hovered_self(self.env, self.paths, id);
        let pointer_pressed = pressed_self(self.env, self.paths, id);
        // 禁用沿已提交祖先链生效，与运行时输入仲裁一致：禁用控件自身与
        // 整棵子树显示禁止光标；非控件容器不因自身禁用改变光标。
        let effective_disabled = inherited_disabled || element.disabled();
        let mut cursor = declared_cursor.unwrap_or(inherited_cursor);
        if effective_disabled && (cursor_control || inherited_cursor == Cursor::NotAllowed) {
            cursor = Cursor::NotAllowed;
        }
        let scene_runs = translated_runs(&content_runs, translation);
        let scene_stops = caret_stops.map(|stops: Vec<CaretStop>| {
            stops
                .into_iter()
                .map(|stop| CaretStop {
                    value_index: stop.value_index,
                    caret: translated_rect(stop.caret, translation),
                })
                .collect()
        });
        for (kind, decoration) in &content_decorations {
            scene.decorations.push(Decoration {
                node: id,
                kind: *kind,
                rect: translated_rect(*decoration, translation),
            });
        }
        if let Some(caret) = caret {
            // caret 与 selection 一样公开场景几何；是否绘制由 caret_visible 决定。
            scene.decorations.push(Decoration {
                node: id,
                kind: DecorationKind::Caret,
                rect: translated_rect(caret, translation),
            });
        }
        // 外轮廓画在边框盒外；绘制记录的保守范围必须覆盖它，否则
        // 焦点环出现/消失时 damage 会漏掉环带所在的旧像素。
        let outline_extent = if resolved.outline_width() > 0.0 {
            (resolved.outline_offset() + resolved.outline_width()).max(0.0)
        } else {
            0.0
        };
        let (local_ink_bounds, local_bounds) = paint_bounds(
            content_rect,
            &content_runs,
            &content_decorations,
            caret,
            content_icon.as_ref(),
            outline_extent,
            resolved.shadow(),
            paint_visuals.as_deref(),
            is_placeholder_text,
        );
        let paint_bounds = world.map_rect(local_bounds);
        let ink_world = world.map_rect(local_ink_bounds);
        let paint = PaintElement {
            paint_key: PaintKey::Node(id),
            id,
            rect: content_rect,
            bounds: local_bounds,
            visual,
            resolved,
            paint_visuals,
            padding: [
                layout.padding.top,
                layout.padding.right,
                layout.padding.bottom,
                layout.padding.left,
            ],
            disabled: element.disabled(),
            hovered,
            pointer_pressed,
            is_placeholder_text,
            decorations: content_decorations,
            text: content_runs,
            caret,
            icon: content_icon,
            image: content_image,
            window_frame_overlay: false,
        };
        scene.elements.push(SceneElement {
            id,
            parent,
            tag: element.tag(),
            rect,
            clip,
            content_rect,
            visual,
            resolved,
            layer,
            disabled: element.disabled(),
            hovered,
            pointer_pressed,
            focused,
            cursor,
            text: scene_runs,
            caret_stops: scene_stops,
            word_ranges,
            placement: None,
            hit_transparent: meta.hit_transparent,
            icon: scene_icon,
            image: scene_image,
            paint_bounds,
        });
        // 命中可见集合 `scene.visible` 严格按边框盒判定（保持 `visible_elements()` 与命中测试精确）；
        // 绘制列表 `scene.paint` 额外纳入精确墨迹范围 `ink_world`（不含 1px 抗锯齿余量），
        // 确保边框盒离屏但外阴影/外轮廓/文本阴影落入视口的元素不会被错误剔除。
        let hit_visible = css_visible
            && if has_transform || paint_clip != clip {
                let transformed_rect = world.map_rect(content_rect);
                (viewport_intersects(rect, self.viewport) && overlaps_clip(rect, clip))
                    || (viewport_intersects(transformed_rect, self.viewport)
                        && overlaps_clip(transformed_rect, paint_clip))
            } else {
                viewport_intersects(rect, self.viewport) && overlaps_clip(rect, clip)
            };
        let paint_visible = hit_visible
            || (css_visible
                && viewport_intersects(ink_world, self.viewport)
                && overlaps_clip(ink_world, paint_clip));
        if paint_visible {
            scene.paint.push(PaintEntry {
                element: paint,
                transform: world,
                clip: paint_clip,
            });
        }
        if hit_visible {
            scene.visible.push((scene.elements.len() - 1) as u32);
        }
        self.emit_scroll_container(
            scene,
            id,
            rect,
            layout,
            clip,
            container,
            resolved.direction(),
            css_visible,
            layer,
        );

        let child_ancestor = ancestor.then(own);
        for child in paint_children(self.layout, node)? {
            self.emit_child(
                child,
                content_scene_origin,
                content_border_origin,
                Some(id),
                content_clip,
                content_paint_clip,
                cursor,
                effective_disabled,
                child_ancestor,
                enter_opacity,
                shaper,
                scene,
                layer,
            )?;
        }
        Ok(())
    }

    /// 记录一个元素容器的滚动度量与覆盖式滚动条。
    #[allow(clippy::too_many_arguments)]
    fn emit_scroll_container(
        &self,
        scene: &mut Scene,
        id: NodeId,
        rect: Rect,
        layout: &TaffyLayout,
        clip: Rect,
        plan: Option<&ContainerPlan>,
        direction: zenui_style::Direction,
        css_visible: bool,
        layer: SceneLayer,
    ) {
        let Some(plan) = plan else {
            return;
        };
        // padding box 是容器自身的边框盒减去边框宽度；它不随容器自己的
        // 滚动偏移移动。
        let padding_box = Rect::new(
            rect.x + layout.border.left,
            rect.y + layout.border.top,
            (rect.width - layout.border.left - layout.border.right).max(0.0),
            (rect.height - layout.border.top - layout.border.bottom).max(0.0),
        );
        scene.scroll_containers.push(ScrollContainer::new(
            Some(id),
            rect,
            padding_box,
            plan.content_width,
            plan.content_height,
            plan.offset,
            plan.max_offset,
            plan.overflow_x,
            plan.overflow_y,
            plan.scrollbar_width,
            layer,
        ));
        if !css_visible {
            return;
        }
        let viewport_rect = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        let bar_clip = intersect_rect(clip, viewport_rect);
        if !intersects(padding_box, bar_clip) {
            return;
        }
        if plan.overflow_y.is_scrollable()
            && let Some(bar) = super::scroll::scrollbar_for(
                padding_box,
                Some(id),
                ScrollAxis::Vertical,
                plan.offset.y(),
                plan.max_offset.y(),
                plan.content_height,
                direction,
                plan.scrollbar_width,
                plan.overflow_y == zenui_style::Overflow::Scroll,
                bar_clip,
            )
        {
            scene.scrollbars.push(bar);
        }
        if plan.overflow_x.is_scrollable()
            && let Some(bar) = super::scroll::scrollbar_for(
                padding_box,
                Some(id),
                ScrollAxis::Horizontal,
                plan.offset.x(),
                plan.max_offset.x(),
                plan.content_width,
                direction,
                plan.scrollbar_width,
                plan.overflow_x == zenui_style::Overflow::Scroll,
                bar_clip,
            )
        {
            scene.scrollbars.push(bar);
        }
    }

    /// 发射一个子节点；页面内容层里的 overlay 根被推迟到 overlay 层。
    #[allow(clippy::too_many_arguments)]
    fn emit_child(
        &mut self,
        child: TaffyNodeId,
        parent_origin: Point,
        parent_content_origin: Point,
        parent: Option<NodeId>,
        clip: Rect,
        paint_clip: Rect,
        inherited_cursor: Cursor,
        inherited_disabled: bool,
        ancestor: PaintMatrix,
        enter_opacity: f32,
        shaper: &mut TextShaper,
        scene: &mut Scene,
        layer: SceneLayer,
    ) -> Result<(), SceneError> {
        let viewport_fixed = self.is_viewport_fixed(child);
        let (origin, content_origin, clip, paint_clip, ancestor) = if viewport_fixed {
            let vp = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
            (Point::ZERO, Point::ZERO, vp, vp, PaintMatrix::IDENTITY)
        } else {
            let (origin, content_origin) =
                self.child_origin(child, parent_origin, parent_content_origin)?;
            (origin, content_origin, clip, paint_clip, ancestor)
        };
        if layer == SceneLayer::Content
            && let Some(id) = self.overlay_root_id(child)
        {
            self.stacking.defer(
                child,
                origin,
                content_origin,
                id,
                clip,
                paint_clip,
                ancestor,
            );
            return Ok(());
        }
        self.emit_node(
            child,
            origin,
            content_origin,
            parent,
            clip,
            paint_clip,
            inherited_cursor,
            inherited_disabled,
            ancestor,
            enter_opacity,
            None,
            shaper,
            scene,
            layer,
        )
    }

    /// 子节点若是环境标记的 overlay 根，返回它的 Node ID。
    fn overlay_root_id(&self, node: TaffyNodeId) -> Option<NodeId> {
        let meta = self.layout.meta.get(&node)?;
        let Kind::Element(id) = meta.kind else {
            return None;
        };
        self.stacking.is_overlay_root(id).then_some(id)
    }

    /// 节点是否为以视口（合成根或独立测量 overlay 根）为包含块的 `position: fixed` 元素。
    fn is_viewport_fixed(&self, node: TaffyNodeId) -> bool {
        self.bases
            .get(&node)
            .is_some_and(|base| self.viewport_icb_roots.contains(base))
            && self
                .layout
                .meta
                .get(&node)
                .and_then(|meta| meta.style.as_ref())
                .is_some_and(|s| s.position == taffy::prelude::Position::Fixed)
    }

    /// 刷新一棵独立放置子树（intrinsic overlay）内全部节点的托管包含块映射。
    fn refresh_bases_subtree(&mut self, root: TaffyNodeId) -> Result<(), SceneError> {
        let mut nodes = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            nodes.push(node);
            for child in self.layout.tree.children(node).map_err(layout_error)? {
                stack.push(child);
            }
        }
        for &node in &nodes {
            self.bases.remove(&node);
        }
        for node in nodes {
            for &hoisted in self
                .layout
                .tree
                .hoisted_children(node)
                .map_err(layout_error)?
            {
                self.bases.insert(hoisted, node);
            }
        }
        Ok(())
    }

    /// 子节点的基址：正常流子节点用声明父节点，绝对定位子节点用包含块。
    fn child_origin(
        &self,
        child: TaffyNodeId,
        parent: Point,
        parent_content: Point,
    ) -> Result<(Point, Point), SceneError> {
        let Some(base) = self.bases.get(&child) else {
            return Ok((parent, parent_content));
        };
        self.origins
            .get(base)
            .copied()
            .ok_or_else(|| SceneError::Layout {
                message: String::from(
                    "an absolutely positioned node was laid out before its containing block",
                ),
            })
    }

    /// 发射一个 overlay 单元；嵌套单元在父单元之后递归发射。
    ///
    /// intrinsic overlay 先独立测量并解析放置，再以最终矩形为原点发射整棵
    /// 子树，并按放置后的布局补算子树内的滚动容器；环境标记的页面根沿用
    /// 页面布局时的原点与提升前裁剪。两者都进入 overlay 层，因此绘制后于
    /// 页面内容、命中先于页面内容。
    fn emit_unit(
        &mut self,
        unit: LiftedRoot,
        pending: &HashMap<NodeId, PendingOverlay>,
        shaper: &mut TextShaper,
        scene: &mut Scene,
        overlay_nodes: &mut u64,
    ) -> Result<(), SceneError> {
        if unit.intrinsic {
            let element =
                self.elements
                    .get(&unit.id)
                    .copied()
                    .ok_or_else(|| SceneError::Layout {
                        message: String::from("an overlay root lost its snapshot element"),
                    })?;
            let spec = OverlaySpec::from_element(element)?;
            let anchor = self.resolve_anchor(&spec, scene)?;
            let (rect, placement, nodes) = self.place_overlay(unit.node, &spec, anchor, shaper)?;
            *overlay_nodes += nodes;
            self.viewport_icb_roots.insert(unit.node);
            self.refresh_bases_subtree(unit.node)?;
            self.refresh_scroll_plan(unit.node, shaper);
            let location = self
                .layout
                .tree
                .layout(unit.node)
                .map_err(layout_error)?
                .location;
            let origin = Point::new(rect.x - location.x, rect.y - location.y);
            // 内容坐标 = 场景坐标 + 滚动偏移；绘制记录在编码时统一减去
            // 条目平移，因此 overlay 不随整页滚动平移。
            let scroll = scene.scroll_offset as f32;
            let content_origin = Point::new(origin.x + scroll, origin.y + scroll);
            let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
            let clip = intersect_rect(viewport, rect);
            // 变换原点来自放置结果；进入动画绕同一原点缩放。
            let transform_origin = Point::new(
                rect.x + placement.transform_origin().x,
                rect.y + placement.transform_origin().y,
            );
            let enter = self.motion.enter(unit.id, transform_origin, spec.slide);
            let (ancestor, enter_opacity) = enter.map_or((PaintMatrix::IDENTITY, 1.0), |enter| {
                (enter.matrix, enter.opacity)
            });
            self.emit_node(
                unit.node,
                origin,
                content_origin,
                None,
                clip,
                clip,
                Cursor::Default,
                false,
                ancestor,
                enter_opacity,
                Some(transform_origin),
                shaper,
                scene,
                SceneLayer::Overlay,
            )?;
            if let Some(element) = scene
                .elements
                .iter_mut()
                .find(|element| element.id() == unit.id)
            {
                element.set_placement(placement);
            }
            if spec.frame == OverlayFrame::Window
                && let Some(entry) = scene
                    .paint
                    .iter_mut()
                    .find(|entry| entry.key() == PaintKey::Node(unit.id))
            {
                entry.element.window_frame_overlay = true;
            }
        } else {
            let deferred = pending.get(&unit.id).ok_or_else(|| SceneError::Layout {
                message: String::from("a promoted overlay root was not deferred by page emission"),
            })?;
            self.emit_node(
                deferred.node,
                deferred.origin,
                deferred.content_origin,
                deferred.parent,
                deferred.clip,
                deferred.paint_clip,
                Cursor::Default,
                false,
                deferred.ancestor,
                1.0,
                None,
                shaper,
                scene,
                SceneLayer::Overlay,
            )?;
        }
        for child in unit.children {
            self.emit_unit(child, pending, shaper, scene, overlay_nodes)?;
        }
        Ok(())
    }

    /// 放置后按当前 Taffy 几何补算 overlay 子树内的滚动容器。
    fn refresh_scroll_plan(&mut self, root: TaffyNodeId, shaper: &mut TextShaper) {
        let Emitter {
            layout,
            plan,
            env,
            bases,
            ..
        } = self;
        super::scroll::plan_subtree(layout, root, env, bases, shaper, &mut plan.containers);
    }

    /// 解析 overlay 的锚点：虚拟点是零尺寸矩形，关系锚点读取已发射元素的
    /// 最终场景矩形与同一帧的有效裁剪。目标不在场景里是显式错误。
    ///
    /// 放置使用未裁剪矩形；可见性与关闭事实共用
    /// [`super::overlay::anchor_visible`]，因此内层滚动容器裁掉锚点时不会
    /// 因为它在窗口 viewport 内而误报可见。
    fn resolve_anchor(
        &self,
        spec: &OverlaySpec,
        scene: &Scene,
    ) -> Result<Option<AnchorGeometry>, SceneError> {
        let viewport = Rect::new(0.0, 0.0, self.viewport.width(), self.viewport.height());
        if let Some(point) = spec.point {
            let rect = Rect::new(point.x, point.y, 0.0, 0.0);
            let visible = anchor_visible(rect, viewport);
            return Ok(Some(AnchorGeometry { rect, visible }));
        }
        if let Some(anchor) = spec.anchor {
            return scene
                .node(anchor)
                .map(|element| {
                    Some(AnchorGeometry {
                        rect: element.rect(),
                        visible: element.resolved_style().is_css_visible()
                            && anchor_visible(element.rect(), element.clip()),
                    })
                })
                .ok_or(SceneError::MissingAnchor {
                    node: spec.node,
                    anchor,
                });
        }
        Ok(None)
    }

    /// 独立测量并放置一个 overlay 根，返回最终矩形、解析结果与重算节点数。
    ///
    /// 测量把放置阶段给出的最大宽高写入 Taffy `max_size`；每次构建先回到
    /// 声明样式再测量，避免上一次的放置限制泄漏到下一次。
    fn place_overlay(
        &mut self,
        root: TaffyNodeId,
        spec: &OverlaySpec,
        anchor: Option<AnchorGeometry>,
        shaper: &mut TextShaper,
    ) -> Result<(Rect, ResolvedPlacement, u64), SceneError> {
        let layout = &mut *self.layout;
        let base = layout
            .meta
            .get(&root)
            .and_then(|meta| meta.style.clone())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay root has no declared layout style"),
            })?;
        let viewport = self.viewport;
        let (rect, placement) = {
            let tree = &mut layout.tree;
            if spec.frame == OverlayFrame::Window {
                // 窗口框架按视口尺寸布局：显式写入根尺寸，子树的百分比、
                // 绝对定位与居中因此都相对窗口客户区解析。
                let mut style = base.clone();
                style.size.width = taffy::style::Dimension::length(viewport.width());
                style.size.height = taffy::style::Dimension::length(viewport.height());
                if tree.style(root).map_err(layout_error)? != &style {
                    tree.set_style(root, style).map_err(layout_error)?;
                }
                let fixed_icb_dir = taffy_direction(self.env.direction());
                tree.compute_layout_with_viewport(
                    root,
                    TaffySize {
                        width: AvailableSpace::MaxContent,
                        height: AvailableSpace::MaxContent,
                    },
                    TaffySize {
                        width: viewport.width(),
                        height: viewport.height(),
                    },
                    fixed_icb_dir,
                    |inputs, _node, context, style, calcs| {
                        measure_leaf(shaper, inputs, context, style, calcs)
                    },
                )
                .map_err(layout_error)?;
                (
                    Rect::new(0.0, 0.0, viewport.width(), viewport.height()),
                    ResolvedPlacement::window_frame(viewport),
                )
            } else {
                let direction = self.env.direction();
                place(
                    spec,
                    anchor,
                    viewport,
                    direction,
                    |cap_width, cap_height| {
                        let mut style = base.clone();
                        if let Some(cap) = cap_width {
                            style.max_size.width = cap_max_size(style.max_size.width, cap);
                        }
                        if let Some(cap) = cap_height {
                            style.max_size.height = cap_max_size(style.max_size.height, cap);
                        }
                        if tree.style(root).map_err(layout_error)? != &style {
                            tree.set_style(root, style).map_err(layout_error)?;
                        }
                        let fixed_icb_dir = taffy_direction(direction);
                        tree.compute_layout_with_viewport(
                            root,
                            TaffySize {
                                width: AvailableSpace::MaxContent,
                                height: AvailableSpace::MaxContent,
                            },
                            TaffySize {
                                width: viewport.width(),
                                height: viewport.height(),
                            },
                            fixed_icb_dir,
                            |inputs, _node, context, style, calcs| {
                                measure_leaf(shaper, inputs, context, style, calcs)
                            },
                        )
                        .map_err(layout_error)?;
                        let size = tree.layout(root).map_err(layout_error)?.size;
                        Ok((size.width, size.height))
                    },
                )?
            }
        };
        let nodes = count_nodes(&self.layout.tree, root);
        Ok((rect, placement, nodes))
    }
}

/// 元素是否可能落在裁剪内；零面积元素仍保留，和视口剔除的谓词一致。
///
/// 退化元素可能携带溢出的 glyph run，因此不能仅因自身面积为零就丢弃。
fn overlaps_clip(rect: Rect, clip: Rect) -> bool {
    clip.width > 0.0
        && clip.height > 0.0
        && rect.x < clip.right()
        && rect.right() > clip.x
        && rect.y < clip.bottom()
        && rect.bottom() > clip.y
}

/// 两个矩形的交集；没有正面积交集时返回零面积矩形。
fn intersect_rect(left: Rect, right: Rect) -> Rect {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let width = (left.right().min(right.right()) - x).max(0.0);
    let height = (left.bottom().min(right.bottom()) - y).max(0.0);
    Rect::new(x, y, width, height)
}

/// 把 Taffy 的最大尺寸限制到 `cap`；已有的更小长度上限保持不变。
fn cap_max_size(value: LengthPercentageAuto, cap: f32) -> LengthPercentageAuto {
    match value.expand() {
        ExpandedLengthPercentageAuto::Length(length) if length <= cap => value,
        _ => LengthPercentageAuto::length(cap),
    }
}

fn add_edit_decorations(
    view: &EditView<'_>,
    focused: bool,
    out: &mut Vec<(DecorationKind, Rect)>,
    caret: &mut Option<Rect>,
) {
    // 占位符没有 selection、组合或可编辑位置：caret 只可能停在值 0。
    if view.placeholder {
        if focused {
            *caret = Some(view.shaped.caret(view.origin, 0));
        }
        return;
    }
    let Some(edit) = view.element.edit() else {
        return;
    };
    if let Some(selection) = edit.selection() {
        for rect in view
            .shaped
            .selection(view.origin, CharRange::new(selection.0, selection.1))
        {
            out.push((DecorationKind::Selection, rect));
        }
    }
    if let Some(preedit) = view.preedit {
        for rect in view.shaped.selection(view.origin, preedit) {
            out.push((
                DecorationKind::PreeditUnderline,
                Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            ));
        }
    }
    if focused {
        *caret = Some(view.shaped.caret(view.origin, edit.caret()));
    }
}
