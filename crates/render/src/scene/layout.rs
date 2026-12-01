//! 场景发射：从保留布局读取 Taffy 几何，产出元素、装饰、行带与视口索引。
//!
//! 发射始终覆盖全部已提交元素，与本次构建走了全量还是保留路径无关；
//! 命中、caret、UIA 边界与显露都读取同一份完整场景。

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
use super::style::{Intrinsic, visual};
use super::{
    CaretStop, Decoration, DecorationKind, LayoutStats, Scene, SceneCache, SceneElement, SceneKey,
    SceneRowBand, display_text, value_index,
};

/// 一个文本输入的已整形显示状态，供 run 与装饰共用。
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
    env: SceneEnv,
    paths: &'a InteractionPaths,
    clip: Rect,
    elements: HashMap<NodeId, &'a SnapshotElement>,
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
        let stats = self.build_layout(snapshot, delta, viewport, env, paths)?;
        let layout = self.layout.as_ref().expect("a layout state after building");
        let shaper = &mut self.shaper;
        emit(layout, snapshot, viewport, env, paths, shaper, stats)
    }
}

fn emit(
    layout: &RetainedLayout,
    snapshot: &PresentationSnapshot,
    viewport: Viewport,
    env: &SceneEnv,
    paths: &InteractionPaths,
    shaper: &mut TextShaper,
    stats: LayoutStats,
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
        key: SceneKey::new(
            snapshot.revision(),
            env.env_generation(),
            paths.generation(),
        ),
        viewport,
        content_extent,
        scroll_offset,
        max_scroll_offset,
        elements: Vec::new(),
        visible: Vec::new(),
        row_bands: Vec::new(),
        decorations: Vec::new(),
        caret_visible: true,
        layout_stats: stats,
    };
    let clip = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
    // 平移发生在布局之后：内容坐标不变，所有 emitted 几何共享同一偏移。
    let origin = Point::new(0.0, 0.0 - scroll_offset as f32);
    let emitter = Emitter {
        layout,
        snapshot,
        env: *env,
        paths,
        clip,
        elements: snapshot
            .elements()
            .map(|element| (element.id(), element))
            .collect(),
    };
    emitter.emit_node(layout.root, origin, shaper, &mut scene)?;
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
    fn emit_node(
        &self,
        node: TaffyNodeId,
        origin: Point,
        shaper: &mut TextShaper,
        scene: &mut Scene,
    ) -> Result<(), SceneError> {
        let layout = self.layout.tree.layout(node).map_err(layout_error)?;
        let rect = Rect::new(
            origin.x + layout.location.x,
            origin.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        if node == self.layout.root {
            for child in self.layout.tree.children(node).map_err(layout_error)? {
                self.emit_node(child, Point::new(rect.x, rect.y), shaper, scene)?;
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
        let mut runs = Vec::new();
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
            let context =
                self.layout
                    .tree
                    .get_node_context(*child)
                    .ok_or_else(|| SceneError::Layout {
                        message: String::from("a text leaf has no content"),
                    })?;
            let shaped = shaper.shape(&context.text, child_rect.width, context.style);
            runs.extend(crate::text::runs(
                &shaped,
                Point::new(child_rect.x, child_rect.y),
            ));
        }

        let intrinsic =
            Intrinsic::from_tag(element.tag()).ok_or_else(|| SceneError::UnsupportedTag {
                node: id,
                tag: element.tag(),
            })?;
        let focused = self.snapshot.focus() == Some(id);
        let mut caret_stops = None;
        if intrinsic == Intrinsic::TextInput && intersects(rect, self.clip) {
            let (content, width) = content_box(rect, layout);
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
            runs.extend(crate::text::runs(&view.layout, content));
            add_edit_decorations(&view, focused, &mut scene.decorations);
            caret_stops = Some(
                crate::text::caret_stops(&view.layout, view.origin, &view.display)
                    .into_iter()
                    .map(|(display_index, caret)| CaretStop {
                        value_index: value_index(display_index, view.preedit, view.composition),
                        caret,
                    })
                    .collect(),
            );
        }

        scene.elements.push(SceneElement {
            id,
            tag: element.tag(),
            rect,
            visual: visual(intrinsic, element),
            resolved,
            disabled: element.disabled(),
            hovered: hovered_self(&self.env, self.paths, id),
            pointer_pressed: pressed_self(&self.env, self.paths, id),
            focused,
            text: runs,
            caret_stops,
        });

        for child in children {
            if self.layout.meta.get(&child).map(|meta| meta.kind) != Some(Kind::Text) {
                self.emit_node(child, Point::new(rect.x, rect.y), shaper, scene)?;
            }
        }
        Ok(())
    }
}

fn add_edit_decorations(view: &EditView<'_>, focused: bool, out: &mut Vec<Decoration>) {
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
            out.push(Decoration {
                node: view.element.id(),
                kind: DecorationKind::Selection,
                rect,
            });
        }
    }
    if let Some(preedit) = view.preedit {
        for rect in crate::text::selection(&view.layout, view.origin, &view.display, preedit) {
            out.push(Decoration {
                node: view.element.id(),
                kind: DecorationKind::PreeditUnderline,
                rect: Rect::new(rect.x, rect.bottom() - 1.0, rect.width, 1.0),
            });
        }
    }
    if focused {
        out.push(Decoration {
            node: view.element.id(),
            kind: DecorationKind::Caret,
            rect: crate::text::caret(&view.layout, view.origin, &view.display, edit.caret()),
        });
    }
}
