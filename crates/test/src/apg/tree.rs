//! 已提交树的 pattern 视图。
//!
//! 视图从已提交快照取结构、关系、tab 顺序与部件槽位，从同一份辅助功能树取
//! 名称、角色与状态：校验读到的就是辅助技术读到的那一份元素。关闭的 overlay
//! 子树与被跳过的装饰叶不在辅助功能树里，视图把它们标为未显示。

use std::collections::HashMap;

use zenui::presentation::{
    NodeId, PresentationSnapshot, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotOrientation,
    SnapshotState,
};
use zenui::style::vocabulary::Role;
use zenui_render::AccessibilitySnapshot;

use crate::{TestError, TestWindow};

/// 元素的关系目标；目标只来自已提交的节点身份。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Relations {
    /// 提供名称的首个目标。
    pub(crate) labelled_by: Option<NodeId>,
    /// 提供名称的全部有序目标。
    pub(crate) labelled_by_all: Vec<NodeId>,
    /// 提供描述的首个目标。
    pub(crate) described_by: Option<NodeId>,
    /// 提供描述的全部有序目标。
    pub(crate) described_by_all: Vec<NodeId>,
    /// 被该控件操作的首个目标。
    pub(crate) controls: Option<NodeId>,
    /// 被该控件操作的全部有序目标。
    pub(crate) controls_all: Vec<NodeId>,
    /// 焦点留在控件上时的活动项。
    pub(crate) active_descendant: Option<NodeId>,
}

/// 视图里的一个元素。
#[derive(Clone, Debug)]
pub(crate) struct PatternNode {
    pub(crate) id: NodeId,
    /// 结构路径，与 [`crate::TestTree`] 的路径同格式。
    pub(crate) path: String,
    pub(crate) tag: &'static str,
    pub(crate) role: Option<Role>,
    /// 辅助技术名称。
    pub(crate) name: String,
    /// `data-slot`：交出该元素的部件槽位。
    pub(crate) slot: Option<String>,
    /// 元素是否出现在辅助功能树里。
    pub(crate) shown: bool,
    /// 自身与祖先都没有关闭 overlay。
    pub(crate) open: bool,
    /// 固有可聚焦语义。
    pub(crate) focusable: bool,
    /// 自身或祖先禁用。
    pub(crate) disabled: bool,
    /// 已提交的 `tab-index`；`None` 是自然顺序，`false` 与负值跳过 Tab。
    pub(crate) tab_index: Option<i32>,
    pub(crate) selected: Option<bool>,
    pub(crate) expanded: Option<bool>,
    pub(crate) checked: Option<bool>,
    pub(crate) pressed: Option<bool>,
    pub(crate) indeterminate: Option<bool>,
    pub(crate) read_only: Option<bool>,
    pub(crate) modal: Option<bool>,
    pub(crate) multi_selectable: Option<bool>,
    pub(crate) orientation: Option<SnapshotOrientation>,
    /// `data-orientation` 数据属性。
    pub(crate) data_orientation: Option<String>,
    pub(crate) level: Option<u8>,
    pub(crate) value: Option<f64>,
    pub(crate) min: Option<f64>,
    pub(crate) max: Option<f64>,
    pub(crate) relations: Relations,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
}

/// 一棵树的 pattern 视图；节点按前序排列。
#[derive(Clone, Debug)]
pub(crate) struct PatternTree {
    nodes: Vec<PatternNode>,
    index: HashMap<NodeId, usize>,
    focus: Option<NodeId>,
    modal_root: Option<usize>,
}

impl PatternTree {
    /// 读取测试视图当前的已提交树。
    pub(crate) fn read(window: &mut TestWindow<'_>) -> Result<Self, TestError> {
        let snapshot = window.snapshot()?;
        let a11y = window.a11y()?;
        Ok(Self::build(&snapshot, a11y))
    }

    fn build(snapshot: &PresentationSnapshot, a11y: &AccessibilitySnapshot) -> Self {
        let mut tree = Self {
            nodes: Vec::new(),
            index: HashMap::new(),
            focus: snapshot.focus(),
            modal_root: None,
        };
        for (position, node) in snapshot.roots().iter().enumerate() {
            if let SnapshotNode::Element(element) = node {
                tree.push(element, None, true, position.to_string(), a11y);
            }
        }
        // 父节点先于子节点入列，祖先的禁用状态因此已经算好。
        for position in 0..tree.nodes.len() {
            let inherited = tree.nodes[position]
                .parent
                .is_some_and(|parent| tree.nodes[parent].disabled);
            tree.nodes[position].disabled |= inherited;
        }
        tree.modal_root = (0..tree.nodes.len()).rev().find(|&position| {
            let node = &tree.nodes[position];
            node.shown
                && node.open
                && node.modal == Some(true)
                && matches!(node.role, Some(Role::Dialog | Role::AlertDialog))
        });
        tree
    }

    fn push(
        &mut self,
        element: &SnapshotElement,
        parent: Option<usize>,
        parent_open: bool,
        path: String,
        a11y: &AccessibilitySnapshot,
    ) {
        let semantics = element.semantics();
        let accessible = a11y.node(element.id());
        let open = parent_open
            && !(element.tag() == "overlay"
                && element.attr("open").and_then(SnapshotAttr::as_bool) == Some(false));
        let range = accessible.and_then(|node| node.range_value());
        let relations = semantics.relations();
        let position = self.nodes.len();
        self.nodes.push(PatternNode {
            id: element.id(),
            path: path.clone(),
            tag: element.tag(),
            role: semantics.role(),
            name: accessible
                .map(|node| node.name().to_owned())
                .unwrap_or_default(),
            slot: element
                .attr("data-slot")
                .and_then(SnapshotAttr::as_text)
                .map(ToOwned::to_owned),
            shown: accessible.is_some(),
            open,
            focusable: semantics.focusable(),
            disabled: element.disabled(),
            tab_index: element.attr("tab-index").and_then(tab_index),
            selected: semantics.state(SnapshotState::Selected),
            expanded: semantics.state(SnapshotState::Expanded),
            checked: semantics.state(SnapshotState::Checked),
            pressed: semantics.state(SnapshotState::Pressed),
            indeterminate: semantics.state(SnapshotState::Indeterminate),
            read_only: semantics.state(SnapshotState::ReadOnly),
            modal: semantics.state(SnapshotState::Modal),
            multi_selectable: semantics.state(SnapshotState::MultiSelectable),
            orientation: semantics.orientation(),
            data_orientation: element
                .attr("data-orientation")
                .and_then(SnapshotAttr::as_text)
                .map(ToOwned::to_owned),
            level: semantics.level(),
            value: range.map(|range| range.value()),
            min: range.map(|range| range.min()),
            max: range.map(|range| range.max()),
            relations: Relations {
                labelled_by: relations.and_then(|relations| relations.labelled_by()),
                labelled_by_all: relations
                    .map(|relations| relations.labelled_by_all().to_vec())
                    .unwrap_or_default(),
                described_by: relations.and_then(|relations| relations.described_by()),
                described_by_all: relations
                    .map(|relations| relations.described_by_all().to_vec())
                    .unwrap_or_default(),
                controls: relations.and_then(|relations| relations.controls()),
                controls_all: relations
                    .map(|relations| relations.controls_all().to_vec())
                    .unwrap_or_default(),
                active_descendant: relations.and_then(|relations| relations.active_descendant()),
            },
            parent,
            children: Vec::new(),
        });
        self.index.insert(element.id(), position);
        if let Some(parent) = parent {
            self.nodes[parent].children.push(position);
        }
        for (child_position, child) in element.children().enumerate() {
            if let SnapshotNode::Element(child) = child {
                self.push(
                    child,
                    Some(position),
                    open,
                    format!("{path}/{child_position}"),
                    a11y,
                );
            }
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn node(&self, position: usize) -> &PatternNode {
        &self.nodes[position]
    }

    pub(crate) fn index_of(&self, id: NodeId) -> Option<usize> {
        self.index.get(&id).copied()
    }

    /// 快照焦点；没有焦点时为 `None`。
    pub(crate) fn focus(&self) -> Option<NodeId> {
        self.focus
    }

    /// `position` 是否等于 `root` 或在它的子树里。
    pub(crate) fn is_in_subtree(&self, position: usize, root: usize) -> bool {
        let mut current = Some(position);
        while let Some(node) = current {
            if node == root {
                return true;
            }
            current = self.nodes[node].parent;
        }
        false
    }

    /// 元素是否在 topmost 模态作用域之外；没有活动作用域时恒为 `false`。
    pub(crate) fn is_inert(&self, position: usize) -> bool {
        self.modal_root
            .is_some_and(|root| !self.is_in_subtree(position, root))
    }

    /// 元素是否可被辅助技术与键盘遇到。
    pub(crate) fn is_shown(&self, position: usize) -> bool {
        self.nodes[position].shown && !self.is_inert(position)
    }

    /// 元素当前是否接受用户操作。
    pub(crate) fn is_enabled(&self, position: usize) -> bool {
        self.is_shown(position) && !self.nodes[position].disabled
    }

    /// 最近的 overlay 祖先，含元素自身；不在 overlay 里时为 `None`。
    pub(crate) fn overlay_of(&self, position: usize) -> Option<usize> {
        let mut current = Some(position);
        while let Some(node) = current {
            if self.nodes[node].tag == "overlay" {
                return Some(node);
            }
            current = self.nodes[node].parent;
        }
        None
    }

    /// 元素是否位于一个已打开的 overlay 里。
    pub(crate) fn is_in_overlay(&self, position: usize) -> bool {
        self.overlay_of(position)
            .is_some_and(|overlay| self.nodes[overlay].open)
    }

    /// `root` 子树里可被辅助技术遇到的全部元素，含 `root` 自身，按前序。
    pub(crate) fn scope(&self, root: usize) -> Vec<usize> {
        let mut out = Vec::new();
        self.collect(root, &mut out);
        out
    }

    fn collect(&self, root: usize, out: &mut Vec<usize>) {
        // 未显示的中间节点仍然下降：spacer 之类的技术节点不在辅助功能树里，
        // 它们下面可能有可被辅助技术遇到的元素。
        if self.is_shown(root) {
            out.push(root);
        }
        for &child in &self.nodes[root].children {
            self.collect(child, out);
        }
    }

    /// `root` 子树里带指定角色之一的元素，含 `root` 自身。
    pub(crate) fn with_role(&self, root: usize, roles: &[Role]) -> Vec<usize> {
        self.scope(root)
            .into_iter()
            .filter(|&position| {
                self.nodes[position]
                    .role
                    .is_some_and(|role| roles.contains(&role))
            })
            .collect()
    }

    /// Tab 会停在 `root` 子树里的元素，按 Tab 顺序。
    pub(crate) fn tab_stops(&self, root: usize) -> Vec<usize> {
        let mut stops: Vec<(usize, Option<i32>, usize)> = self
            .scope(root)
            .into_iter()
            .filter(|&position| {
                let node = &self.nodes[position];
                node.focusable && !node.disabled && node.tab_index.is_none_or(|value| value >= 0)
            })
            .enumerate()
            .map(|(order, position)| (position, self.nodes[position].tab_index, order))
            .collect();
        stops.sort_by(|left, right| match (left.1, right.1) {
            (Some(left_value), Some(right_value)) => {
                left_value.cmp(&right_value).then(left.2.cmp(&right.2))
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => left.2.cmp(&right.2),
        });
        stops.into_iter().map(|(position, _, _)| position).collect()
    }

    /// `root` 子树里可以被聚焦的元素，含 Tab 跳过的那些。
    pub(crate) fn focusables(&self, root: usize) -> Vec<usize> {
        self.scope(root)
            .into_iter()
            .filter(|&position| self.nodes[position].focusable && !self.nodes[position].disabled)
            .collect()
    }

    /// 命名 `popup` 的 `controls` 关系所在的元素；它必须在 popup 之外。
    pub(crate) fn trigger_of(&self, popup: usize) -> Option<usize> {
        let id = self.nodes[popup].id;
        (0..self.nodes.len()).find(|&position| {
            position != popup
                && self.is_shown(position)
                && !self.is_in_subtree(position, popup)
                && self.nodes[position].relations.controls_all.contains(&id)
        })
    }

    /// `element` 的 `controls` 指向的、带指定角色之一的已显示元素。
    pub(crate) fn popup_of(&self, element: usize, roles: &[Role]) -> Option<usize> {
        self.nodes[element]
            .relations
            .controls_all
            .iter()
            .copied()
            .find_map(|target| {
                let position = self.index_of(target)?;
                (self.is_shown(position)
                    && self.nodes[position]
                        .role
                        .is_some_and(|role| roles.contains(&role)))
                .then_some(position)
            })
    }

    /// 失败信息里的元素描述：部件槽位、标签、角色、名称与结构路径。
    pub(crate) fn describe(&self, position: Option<usize>) -> String {
        let Some(position) = position else {
            return "nothing".to_owned();
        };
        let node = &self.nodes[position];
        let mut element = node.tag.to_owned();
        if let Some(role) = node.role {
            element.push_str(&format!("[role={}]", role.name()));
        }
        let name = node.name.trim();
        if !name.is_empty() {
            let mut short: String = name.chars().take(24).collect();
            if name.chars().count() > 24 {
                short.push('…');
            }
            element.push_str(&format!(" \"{short}\""));
        }
        element.push_str(&format!(" at {}", node.path));
        match &node.slot {
            Some(slot) => format!("part \"{slot}\" ({element})"),
            None => element,
        }
    }
}

/// 已提交的 `tab-index`：布尔直接表示是否进入 Tab，文本按整数解析。
fn tab_index(attr: &SnapshotAttr) -> Option<i32> {
    if let Some(enabled) = attr.as_bool() {
        return Some(if enabled { 0 } else { -1 });
    }
    attr.as_text()?.trim().parse::<i32>().ok()
}
