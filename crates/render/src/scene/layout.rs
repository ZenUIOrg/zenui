//! 场景布局结果：Taffy 重排、内容范围、滚动偏移、元素与装饰发射。

use taffy::NodeId as TaffyNodeId;
use taffy::Size as TaffySize;
use taffy::prelude::AvailableSpace;
use zenui_presentation::{SnapshotElement, SnapshotNode};

use crate::SceneError;
use crate::layout::geometry::{Point, Rect, Viewport, intersects, viewport_intersects};
use crate::layout::{content_box, layout_error, measure_leaf, root_style};
use crate::text::{self, CharRange, TextShaper};

use super::build::{Builder, Kind};
use super::interaction::{hovered_self, pressed_self};
use super::style::{Intrinsic, visual};
use super::{
    CaretStop, Decoration, DecorationKind, Scene, SceneCache, SceneElement, SceneKey, SceneRowBand,
    display_text, value_index,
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

impl<'a> Builder<'a> {
    pub(super) fn build(
        mut self,
        viewport: Viewport,
        cache: &mut SceneCache,
    ) -> Result<Scene, SceneError> {
        let shaper = &mut cache.shaper;
        let mut roots = Vec::new();
        for root in self.snapshot.roots() {
            match root {
                SnapshotNode::Element(element) => roots.push(self.build_element(element, true)?),
                SnapshotNode::Text(_) => return Err(SceneError::BareRootText),
            }
        }
        let root = self
            .tree
            .new_with_children(root_style(viewport), &roots)
            .map_err(layout_error)?;
        self.kinds.insert(root, Kind::Root);

        let available = TaffySize {
            width: AvailableSpace::Definite(viewport.width()),
            height: AvailableSpace::MaxContent,
        };
        self.tree
            .compute_layout_with_measure(root, available, |inputs, _node, context, style| {
                measure_leaf(shaper, inputs, context, style)
            })
            .map_err(layout_error)?;

        let root_size = self.tree.layout(root).map_err(layout_error)?.size;
        // Taffy 把尺寸对齐到整像素；内容范围仍报告 viewport 的精确逻辑宽度，
        // 并把高度夹到不低于 viewport，保持公开不变式。
        let content_extent = Rect::new(
            0.0,
            0.0,
            viewport.width(),
            root_size.height.max(viewport.height()),
        );
        let max_scroll_offset = (content_extent.height - viewport.height()).max(0.0) as i32;
        let scroll_offset = self.env.scroll_offset().clamp(0, max_scroll_offset);
        let mut scene = Scene {
            key: SceneKey::new(
                self.snapshot.revision(),
                self.env.env_generation(),
                self.paths.generation(),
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
        };
        let clip = Rect::new(0.0, 0.0, viewport.width(), viewport.height());
        // 平移发生在布局之后：内容坐标不变，所有 emitted 几何共享同一偏移。
        let origin = Point::new(0.0, 0.0 - scroll_offset as f32);
        self.emit(shaper, root, origin, &mut scene, clip)?;
        // 与 GPU 剔除谓词一致：视口内的点只可能命中这份索引里的元素。
        scene.visible = scene
            .elements
            .iter()
            .enumerate()
            .filter(|(_, element)| viewport_intersects(element.rect(), viewport))
            .map(|(index, _)| index as u32)
            .collect();
        for band in self.snapshot.row_bands() {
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

    fn emit(
        &self,
        shaper: &mut TextShaper,
        node: TaffyNodeId,
        origin: Point,
        scene: &mut Scene,
        clip: Rect,
    ) -> Result<(), SceneError> {
        let layout = self.tree.layout(node).map_err(layout_error)?;
        let rect = Rect::new(
            origin.x + layout.location.x,
            origin.y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        let kind = self
            .kinds
            .get(&node)
            .copied()
            .ok_or_else(|| SceneError::Layout {
                message: String::from("a laid-out node has no scene kind"),
            })?;
        match kind {
            Kind::Root => {
                for child in self.tree.children(node).map_err(layout_error)? {
                    self.emit(shaper, child, Point::new(rect.x, rect.y), scene, clip)?;
                }
            }
            Kind::Element(id) => {
                let element =
                    self.elements
                        .get(&id)
                        .copied()
                        .ok_or_else(|| SceneError::Layout {
                            message: String::from("the snapshot lost a laid-out element"),
                        })?;
                let children = self.tree.children(node).map_err(layout_error)?;
                let resolved =
                    self.resolved
                        .get(&node)
                        .copied()
                        .ok_or_else(|| SceneError::Layout {
                            message: String::from("a laid-out element has no resolved style"),
                        })?;
                let mut runs = Vec::new();
                for child in &children {
                    if self.kinds.get(child) != Some(&Kind::Text) {
                        continue;
                    }
                    let child_layout = self.tree.layout(*child).map_err(layout_error)?;
                    let child_rect = Rect::new(
                        rect.x + child_layout.location.x,
                        rect.y + child_layout.location.y,
                        child_layout.size.width,
                        child_layout.size.height,
                    );
                    if !intersects(child_rect, clip) {
                        continue;
                    }
                    let context =
                        self.tree
                            .get_node_context(*child)
                            .ok_or_else(|| SceneError::Layout {
                                message: String::from("a text leaf has no content"),
                            })?;
                    let shaped = shaper.shape(&context.text, child_rect.width, context.style);
                    runs.extend(text::runs(&shaped, Point::new(child_rect.x, child_rect.y)));
                }

                let intrinsic = Intrinsic::from_tag(element.tag()).ok_or_else(|| {
                    SceneError::UnsupportedTag {
                        node: id,
                        tag: element.tag(),
                    }
                })?;
                let focused = self.snapshot.focus() == Some(id);
                let mut caret_stops = None;
                if intrinsic == Intrinsic::TextInput && intersects(rect, clip) {
                    let (content, width) = content_box(rect, layout);
                    let (display, preedit, composition) = display_text(element);
                    let layout = shaper.shape(&display, width, resolved.text_style());
                    let view = EditView {
                        element,
                        display,
                        preedit,
                        composition,
                        layout,
                        origin: content,
                    };
                    runs.extend(text::runs(&view.layout, content));
                    add_edit_decorations(&view, focused, &mut scene.decorations);
                    caret_stops = Some(
                        text::caret_stops(&view.layout, view.origin, &view.display)
                            .into_iter()
                            .map(|(display_index, caret)| CaretStop {
                                value_index: value_index(
                                    display_index,
                                    view.preedit,
                                    view.composition,
                                ),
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
                    if self.kinds.get(&child) != Some(&Kind::Text) {
                        self.emit(shaper, child, Point::new(rect.x, rect.y), scene, clip)?;
                    }
                }
            }
            Kind::Text => {}
        }
        Ok(())
    }
}

fn add_edit_decorations(view: &EditView<'_>, focused: bool, out: &mut Vec<Decoration>) {
    let Some(edit) = view.element.edit() else {
        return;
    };
    if let Some(selection) = edit.selection() {
        for rect in text::selection(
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
        for rect in text::selection(&view.layout, view.origin, &view.display, preedit) {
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
            rect: text::caret(&view.layout, view.origin, &view.display, edit.caret()),
        });
    }
}
