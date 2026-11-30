//! 从 presentation snapshot 构建 Taffy 树：元素分类、属性校验与样式输入。

use std::collections::HashMap;

use taffy::NodeId as TaffyNodeId;
use taffy::prelude::{Style, TaffyTree};
use zenui_presentation::{Appearance, NodeId, PresentationSnapshot, SnapshotElement, SnapshotNode};

use crate::SceneError;
use crate::layout::{
    button_style, checkbox_style, container_style, input_style, layout_error, text_container_style,
    text_leaf_style, with_grow,
};
use crate::text::TextContext;

use super::display_text;
use super::interaction::{InteractionPaths, SceneEnv, hovered_path_contains, press_path_contains};
use super::style::{ElementState, Intrinsic, ResolvedStyle, resolve_style};

/// 语义或布局属性。class 与 style:* 不在其中：场景 seam 不理解它们，
/// 因此显式报错而不是静默丢弃。
const SUPPORTED_ATTRS: &[&str] = &[
    "value",
    "checked",
    "disabled",
    "aria:label",
    "aria:pressed",
    "role",
    "type",
    "id",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Root,
    Element(NodeId),
    Text,
}

pub(super) struct Builder<'a> {
    pub(super) snapshot: &'a PresentationSnapshot,
    pub(super) env: SceneEnv,
    pub(super) paths: &'a InteractionPaths,
    pub(super) tree: TaffyTree<TextContext>,
    pub(super) kinds: HashMap<TaffyNodeId, Kind>,
    pub(super) resolved: HashMap<TaffyNodeId, ResolvedStyle>,
    /// emit 按 Node ID 取快照元素；snapshot 的公开查找是线性的。
    pub(super) elements: HashMap<NodeId, &'a SnapshotElement>,
}

impl<'a> Builder<'a> {
    pub(super) fn new(
        snapshot: &'a PresentationSnapshot,
        env: SceneEnv,
        paths: &'a InteractionPaths,
    ) -> Self {
        Self {
            snapshot,
            env,
            paths,
            tree: TaffyTree::new(),
            kinds: HashMap::new(),
            resolved: HashMap::new(),
            elements: snapshot
                .elements()
                .map(|element| (element.id(), element))
                .collect(),
        }
    }

    pub(super) fn build_element(
        &mut self,
        element: &SnapshotElement,
        top_level: bool,
    ) -> Result<TaffyNodeId, SceneError> {
        let intrinsic =
            Intrinsic::from_tag(element.tag()).ok_or_else(|| SceneError::UnsupportedTag {
                node: element.id(),
                tag: element.tag(),
            })?;
        for attr in element.attrs() {
            if !SUPPORTED_ATTRS.contains(&attr.name()) {
                return Err(SceneError::UnsupportedAttribute {
                    node: element.id(),
                    name: attr.name(),
                });
            }
        }
        if intrinsic.is_leaf() && !element.children().is_empty() {
            return Err(SceneError::UnsupportedContent {
                node: element.id(),
                reason: "a leaf intrinsic cannot have children",
            });
        }

        let role = element.attr("role").and_then(|attr| attr.as_text());
        let row =
            intrinsic == Intrinsic::Form || matches!(role, Some("group" | "toolbar" | "listitem"));
        let main = role == Some("main");
        let base = match intrinsic {
            Intrinsic::TextInput => input_style(),
            Intrinsic::Checkbox => checkbox_style(),
            Intrinsic::Button => button_style(),
            Intrinsic::Text => text_container_style(),
            Intrinsic::View | Intrinsic::Form => container_style(row, main),
        };
        let state = ElementState {
            dark: self.snapshot.appearance() == Appearance::Dark,
            hovered: hovered_path_contains(&self.env, self.paths, element.id()),
            focus: self.snapshot.focus() == Some(element.id()),
            focus_visible: self.env.focus_visible() && self.snapshot.focus() == Some(element.id()),
            pressed: press_path_contains(&self.env, self.paths, element.id()),
            disabled: element.disabled(),
            checked: element.checked().unwrap_or(false),
            aria_pressed: element.pressed(),
        };
        let (style, resolved) = resolve_style(
            with_grow(base, top_level),
            element.id(),
            element.styles(),
            state,
            self.env.text_scale_percent(),
        )?;
        let node = match intrinsic {
            Intrinsic::TextInput => {
                let (display, _, _) = display_text(element);
                self.tree
                    .new_leaf_with_context(style, TextContext::new(display, resolved.text_style()))
                    .map_err(layout_error)?
            }
            Intrinsic::Checkbox => self.tree.new_leaf(style).map_err(layout_error)?,
            Intrinsic::Button | Intrinsic::Text | Intrinsic::View | Intrinsic::Form => {
                self.container(element, style, resolved)?
            }
        };
        self.kinds.insert(node, Kind::Element(element.id()));
        self.resolved.insert(node, resolved);
        Ok(node)
    }

    fn container(
        &mut self,
        element: &SnapshotElement,
        style: Style,
        resolved: ResolvedStyle,
    ) -> Result<TaffyNodeId, SceneError> {
        let mut children = Vec::new();
        for child in element.children() {
            match child {
                SnapshotNode::Element(element) => {
                    children.push(self.build_element(element, false)?)
                }
                SnapshotNode::Text(text) => children.push(self.build_text(text.text(), resolved)?),
            }
        }
        self.tree
            .new_with_children(style, &children)
            .map_err(layout_error)
    }

    fn build_text(
        &mut self,
        text: &str,
        resolved: ResolvedStyle,
    ) -> Result<TaffyNodeId, SceneError> {
        let node = self
            .tree
            .new_leaf_with_context(
                text_leaf_style(),
                TextContext::new(text.to_owned(), resolved.text_style()),
            )
            .map_err(layout_error)?;
        self.kinds.insert(node, Kind::Text);
        Ok(node)
    }
}
