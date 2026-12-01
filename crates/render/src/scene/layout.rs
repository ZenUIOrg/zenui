//! 场景发射：从保留布局读取 Taffy 几何，产出元素、装饰、行带与视口索引。
//!
//! 发射始终覆盖全部已提交元素，与本次构建走了全量还是保留路径无关；
//! 命中、caret、UIA 边界与显露都读取同一份完整场景。
//!
//! 每个可见元素同时产出一份内容坐标的绘制载荷（[`PaintElement`]）。场景几何
//! 是内容坐标减去滚动偏移；绘制载荷保持未平移坐标，滚动只改变绘制时应用的
//! 偏移，因此未变化的元素不会因为滚动而重写记录（ADR-0010 / ADR-0042）。

use std::collections::HashMap;

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationDelta, PresentationSnapshot, SnapshotElement};

use crate::SceneError;
use crate::layout::geometry::{Point, Rect, Viewport, intersects, viewport_intersects};
use crate::layout::{content_box, layout_error};
use crate::text::{CharRange, TextShaper};

use super::build::Kind;
use super::interaction::{InteractionPaths, SceneEnv, hovered_self, pressed_self};
use super::retained::RetainedLayout;
use super::stacking::{SceneLayer, Stacking, paint_children, z_index_of};
use super::style::{Intrinsic, visual};
use super::{
    CaretStop, Decoration, DecorationKind, LayoutStats, PaintElement, Scene, SceneCache,
    SceneElement, SceneKey, SceneRowBand, TextRun, display_text, next_scene_id, value_index,
};

/// 一个文本输入的已整形显示状态，供 run 与装饰共用。
///
/// `origin` 是内容坐标下的内容盒原点；发射时只整形一次，场景坐标由内容
/// 坐标统一平移得到。
struct EditView<'a> {
    element: &'a SnapshotElement,
    display: String,
    preedit: Option<CharRange>,
    composition: Option<(usize, usize)>,
    layout: parley::Layout<()>,
    origin: Point,
}

struct Emitter<'a> {
    layout: &'a RetainedLayout,
    snapshot: &'a PresentationSnapshot,
    env: &'a SceneEnv,
    paths: &'a InteractionPaths,
    clip: Rect,
    viewport: Viewport,
    elements: HashMap<NodeId, &'a SnapshotElement>,
    /// 绝对定位节点 → 它的包含块；Taffy 把这些节点的 `location` 记为相对
    /// 包含块，而不是声明父节点。
    bases: &'a HashMap<TaffyNodeId, TaffyNodeId>,
    /// 已发射节点的边框盒原点（场景坐标与内容坐标），按 Taffy 节点索引。
    ///
    /// 包含块总是已发射的祖先，因此绝对定位节点取基址时它已在表里。
    origins: HashMap<TaffyNodeId, (Point, Point)>,
    /// 同级 z 排序与 overlay 根提升；页面内容发射完后取出 overlay 根。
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
        let layout = self.layout.as_ref().expect("a layout state after building");
        let shaper = &mut self.shaper;
        emit(
            layout, snapshot, viewport, env, paths, shaper, stats, palette,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn emit(
    layout: &RetainedLayout,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    stats: LayoutStats,
    palette: crate::gpu::RenderPalette,
) -> Result<Scene, SceneError> {
    let root_layout = layout.tree.layout(layout.root).map_err(layout_error)?;
    // Taffy 把尺寸对齐到整像素；内容范围仍报告 viewport 的精确逻辑宽度，
    // 并把高度夹到不低于 viewport，保持公开不变式。
    let content_extent = Rect::new(
        0.0,
        0.0,
        viewport.width(),
        root_layout.size.height.max(viewport.height()),
    );
    let max_scroll_offset = (content_extent.height - viewport.height()).max(0.0) as i32;
    let scroll_offset = env.scroll_offset().clamp(0, max_scroll_offset);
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
        elements: Vec::new(),
        visible: Vec::new(),
        paint: Vec::new(),
        row_bands: Vec::new(),
        decorations: Vec::new(),
        caret_visible: true,
        layout_stats: stats,
    };
    let clip = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    // 平移发生在布局之后：内容坐标不变，所有 emitted 几何共享同一偏移。
    let origin = Point::new(0.0, 0.0 - scroll_offset as f32);
    let bases = hoisted_bases(layout)?;
    let mut emitter = Emitter {
        layout,
        snapshot,
        env,
        paths,
        clip,
        viewport,
        elements: snapshot
            .elements()
            .map(|element| (element.id(), element))
            .collect(),
        bases: &bases,
        origins: HashMap::new(),
        stacking: Stacking::new(snapshot, env),
    };
    emitter.emit_node(
        layout.root,
        origin,
        Point::ZERO,
        None,
        shaper,
        &mut scene,
        SceneLayer::Content,
    )?;
    // overlay 层在页面内容之后发射：绘制覆盖内容，反向命中先于内容。
    // 层内根按 z-index 与快照逻辑顺序排序，子树内部仍按同级规则。
    let overlays = emitter.stacking.take_pending();
    for overlay in overlays {
        emitter.emit_node(
            overlay.node,
            overlay.origin,
            overlay.content_origin,
            overlay.parent,
            shaper,
            &mut scene,
            SceneLayer::Overlay,
        )?;
    }
    // 与 GPU 剔除谓词一致：视口内的点只可能命中这份索引里的元素。
    scene.visible = scene
        .elements
        .iter()
        .enumerate()
        .filter(|(_, element)| viewport_intersects(element.rect(), viewport))
        .map(|(index, _)| index as u32)
        .collect();
    for band in snapshot.row_bands() {
        let element = scene
            .elements
            .iter()
            .find(|element| element.id() == band.top())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("a row band lost its top spacer"),
            })?;
        scene.row_bands.push(SceneRowBand {
            key: band.key(),
            top: element.rect().y + scroll_offset as f32,
            row_height: band.row_height().resolve(element.resolved.font_size()),
            first_row: band.first_row(),
            total_rows: band.total_rows(),
        });
    }
    Ok(scene)
}

impl Emitter<'_> {
    /// 发射一个节点；`origin` 是场景坐标原点（含滚动平移），`content_origin`
    /// 是同一节点的未平移内容坐标原点。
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
        self.origins
            .insert(node, (border_origin, content_border_origin));
        if node == self.layout.root {
            for child in paint_children(self.layout, node)? {
                self.emit_child(
                    child,
                    border_origin,
                    content_border_origin,
                    parent,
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
        let Kind::Element(id) = meta.kind else {
            return Ok(());
        };
        let element = self
            .elements
            .get(&id)
            .copied()
            .ok_or_else(|| SceneError::Layout {
                message: String::from("the snapshot lost a laid-out element"),
            })?;
        let resolved = meta.resolved.ok_or_else(|| SceneError::Layout {
            message: String::from("a laid-out element has no resolved style"),
        })?;
        let children = self.layout.tree.children(node).map_err(layout_error)?;
        // 文本 run 直接以内容坐标整形：滚动偏移不参与 shaping，也不进入记录。
        let mut content_runs: Vec<TextRun> = Vec::new();
        for child in &children {
            if self.layout.meta.get(child).map(|meta| meta.kind) != Some(Kind::Text) {
                continue;
            }
            let child_layout = self.layout.tree.layout(*child).map_err(layout_error)?;
            let child_rect = Rect::new(
                rect.x + child_layout.location.x,
                rect.y + child_layout.location.y,
                child_layout.size.width,
                child_layout.size.height,
            );
            if !intersects(child_rect, self.clip) {
                continue;
            }
            let child_content = Rect::new(
                content_rect.x + child_layout.location.x,
                content_rect.y + child_layout.location.y,
                child_layout.size.width,
                child_layout.size.height,
            );
            let context =
                self.layout
                    .tree
                    .get_node_context(*child)
                    .ok_or_else(|| SceneError::Layout {
                        message: String::from("a text leaf has no content"),
                    })?;
            let shaped = shaper.shape(&context.text, child_content.width, context.style);
            content_runs.extend(crate::text::runs(
                &shaped,
                Point::new(child_content.x, child_content.y),
            ));
        }

        let intrinsic =
            Intrinsic::from_tag(element.tag()).ok_or_else(|| SceneError::UnsupportedTag {
                node: id,
                tag: element.tag(),
            })?;
        let focused = self.snapshot.focus() == Some(id);
        let mut content_decorations: Vec<(DecorationKind, Rect)> = Vec::new();
        let mut caret = None;
        let mut caret_stops = None;
        if intrinsic == Intrinsic::TextInput && intersects(rect, self.clip) {
            let (content, width) = content_box(content_rect, layout);
            let (display, preedit, composition) = display_text(element);
            let text_layout = shaper.shape(&display, width, resolved.text_style());
            let view = EditView {
                element,
                display,
                preedit,
                composition,
                layout: text_layout,
                origin: content,
            };
            content_runs.extend(crate::text::runs(&view.layout, content));
            add_edit_decorations(&view, focused, &mut content_decorations, &mut caret);
            caret_stops = Some(
                crate::text::caret_stops(&view.layout, view.origin, &view.display)
                    .into_iter()
                    .map(|(display_index, stop)| CaretStop {
                        value_index: value_index(display_index, view.preedit, view.composition),
                        caret: stop,
                    })
                    .collect(),
            );
        }

        let visual = visual(intrinsic, element);
        let hovered = hovered_self(self.env, self.paths, id);
        let pointer_pressed = pressed_self(self.env, self.paths, id);
        let offset = -(scene.scroll_offset as f32);
        let scene_runs = translated_runs(&content_runs, offset);
        let scene_stops = caret_stops.map(|stops: Vec<CaretStop>| {
            stops
                .into_iter()
                .map(|stop| CaretStop {
                    value_index: stop.value_index,
                    caret: translated_rect(stop.caret, offset),
                })
                .collect()
        });
        for (kind, decoration) in &content_decorations {
            scene.decorations.push(Decoration {
                node: id,
                kind: *kind,
                rect: translated_rect(*decoration, offset),
            });
        }
        if let Some(caret) = caret {
            // caret 与 selection 一样公开场景几何；是否绘制由 caret_visible 决定。
            scene.decorations.push(Decoration {
                node: id,
                kind: DecorationKind::Caret,
                rect: translated_rect(caret, offset),
            });
        }
        let paint = PaintElement {
            id,
            rect: content_rect,
            bounds: paint_bounds(content_rect, &content_runs, &content_decorations, caret),
            visual,
            resolved,
            disabled: element.disabled(),
            hovered,
            pointer_pressed,
            decorations: content_decorations,
            text: content_runs,
            caret,
        };
        scene.elements.push(SceneElement {
            id,
            parent,
            tag: element.tag(),
            rect,
            visual,
            resolved,
            layer,
            disabled: element.disabled(),
            hovered,
            pointer_pressed,
            focused,
            text: scene_runs,
            caret_stops: scene_stops,
        });
        // 可见性只取决于平移后的边框盒与 viewport，与公开索引使用同一谓词。
        if viewport_intersects(rect, self.viewport) {
            scene.visible.push((scene.elements.len() - 1) as u32);
            scene.paint.push(paint);
        }

        for child in paint_children(self.layout, node)? {
            self.emit_child(
                child,
                border_origin,
                content_border_origin,
                Some(id),
                shaper,
                scene,
                layer,
            )?;
        }
        Ok(())
    }

    /// 发射一个子节点；页面内容层里的 overlay 根被推迟到 overlay 层。
    #[allow(clippy::too_many_arguments)]
    fn emit_child(
        &mut self,
        child: TaffyNodeId,
        parent_origin: Point,
        parent_content_origin: Point,
        parent: Option<NodeId>,
        shaper: &mut TextShaper,
        scene: &mut Scene,
        layer: SceneLayer,
    ) -> Result<(), SceneError> {
        let (origin, content_origin) =
            self.child_origin(child, parent_origin, parent_content_origin)?;
        if layer == SceneLayer::Content
            && let Some(id) = self.overlay_root_id(child)
        {
            self.stacking.defer(
                child,
                origin,
                content_origin,
                parent,
                z_index_of(self.layout, child),
                id,
            );
            return Ok(());
        }
        self.emit_node(child, origin, content_origin, parent, shaper, scene, layer)
    }

    /// 子节点若是环境标记的 overlay 根，返回它的 Node ID。
    fn overlay_root_id(&self, node: TaffyNodeId) -> Option<NodeId> {
        let meta = self.layout.meta.get(&node)?;
        let Kind::Element(id) = meta.kind else {
            return None;
        };
        self.stacking.is_overlay_root(id).then_some(id)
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
}

/// 每个绝对定位节点 → 它的包含块。
///
/// 包含块由已完成的 Taffy 布局记录：节点自己的 `hoisted_children` 就是它
/// 认领的绝对定位盒子。文本 leaf 没有样式，只能是他人的包含块内容，不登记。
fn hoisted_bases(layout: &RetainedLayout) -> Result<HashMap<TaffyNodeId, TaffyNodeId>, SceneError> {
    let mut bases = HashMap::new();
    for node in layout
        .meta
        .keys()
        .copied()
        .chain(std::iter::once(layout.root))
    {
        for child in layout.tree.hoisted_children(node).map_err(layout_error)? {
            bases.insert(*child, node);
        }
    }
    Ok(bases)
}

/// 场景坐标下的 run：内容坐标统一平移；shaping 本身与偏移无关。
fn translated_runs(runs: &[TextRun], offset: f32) -> Vec<TextRun> {
    runs.iter()
        .map(|run| {
            TextRun::new(
                run.font().clone(),
                run.font_size(),
                run.normalized_coords().to_vec(),
                run.baseline() + offset,
                run.glyphs()
                    .iter()
                    .map(|glyph| super::PositionedGlyph {
                        id: glyph.id,
                        x: glyph.x,
                        y: glyph.y + offset,
                        advance: glyph.advance,
                    })
                    .collect(),
            )
        })
        .collect()
}

fn translated_rect(rect: Rect, offset: f32) -> Rect {
    Rect::new(rect.x, rect.y + offset, rect.width, rect.height)
}

/// 一个元素可能覆盖的范围：边框盒并上字形与装饰的越界部分；内容坐标。
///
/// damage 用旧/新 bounds 的并集作为保守超集；字形竖直范围按 baseline 上下
/// 各一个字号的粗估留足余量，并再向外扩一个逻辑像素覆盖描边与抗锯齿在
/// 边框盒外的半个像素。宁大勿漏。
fn paint_bounds(
    rect: Rect,
    runs: &[TextRun],
    decorations: &[(DecorationKind, Rect)],
    caret: Option<Rect>,
) -> Rect {
    let mut left = rect.x;
    let mut top = rect.y;
    let mut right = rect.right();
    let mut bottom = rect.bottom();
    let mut include = |candidate: Rect| {
        left = left.min(candidate.x);
        top = top.min(candidate.y);
        right = right.max(candidate.right());
        bottom = bottom.max(candidate.bottom());
    };
    for run in runs {
        let size = run.font_size();
        include(Rect::new(
            run.glyphs()
                .iter()
                .map(|glyph| glyph.x)
                .fold(f32::MAX, f32::min),
            run.baseline() - size,
            0.0,
            size * 2.0,
        ));
        for glyph in run.glyphs() {
            include(Rect::new(
                glyph.x.min(glyph.x + glyph.advance),
                run.baseline() - size,
                glyph.advance.abs(),
                size * 2.0,
            ));
        }
    }
    for (_, decoration) in decorations {
        include(*decoration);
    }
    if let Some(caret) = caret {
        include(caret);
    }
    Rect::new(
        left - 1.0,
        top - 1.0,
        right - left + 2.0,
        bottom - top + 2.0,
    )
}

fn add_edit_decorations(
    view: &EditView<'_>,
    focused: bool,
    out: &mut Vec<(DecorationKind, Rect)>,
    caret: &mut Option<Rect>,
) {
    let Some(edit) = view.element.edit() else {
        return;
    };
    if let Some(selection) = edit.selection() {
        for rect in crate::text::selection(
            &view.layout,
            view.origin,
            &view.display,
            CharRange::new(selection.0, selection.1),
        ) {
            out.push((DecorationKind::Selection, rect));
        }
    }
    if let Some(preedit) = view.preedit {
        for rect in crate::text::selection(&view.layout, view.origin, &view.display, preedit) {
            out.push((
                DecorationKind::PreeditUnderline,
                Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            ));
        }
    }
    if focused {
        *caret = Some(crate::text::caret(
            &view.layout,
            view.origin,
            &view.display,
            edit.caret(),
        ));
    }
}
