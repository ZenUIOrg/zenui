//! 已提交呈现的结构投影。
//!
//! 投影去掉 `NodeId`、runtime 顺序与平台指针，只保留结构路径、标签、文本、
//! 属性和编辑状态。黄金断言使用结构路径，派发仍由 `TestWindow` 按标签解析。

use std::collections::HashMap;

use zenui::presentation::{
    NodeId, PresentationSnapshot, SnapshotAction, SnapshotElement, SnapshotNode, SnapshotValue,
};
use zenui::style::Length;

/// 一棵已提交呈现的结构投影。
#[derive(Clone, Debug, PartialEq)]
pub struct TestTree {
    /// 快照 revision。
    pub revision: u64,
    /// 根节点，按呈现顺序。
    pub roots: Vec<TestNode>,
    /// 焦点节点的结构路径。
    pub focus: Option<String>,
    /// 窗口化 `For` 的行带元数据。
    pub row_bands: Vec<TestBand>,
}

/// 投影中的一个节点：元素或文本。
#[derive(Clone, Debug, PartialEq)]
pub struct TestNode {
    /// 结构路径，例如 `0/2` 或 `0/2/#text`。
    pub path: String,
    /// intrinsic 标签；文本节点是 `#text`。
    pub tag: &'static str,
    /// `id` 属性。
    pub id: Option<String>,
    /// `label`；旧名 `aria:label` 仍被接受。
    pub label: Option<String>,
    /// 直接文本子节点的拼接；文本节点是自身内容。
    pub text: String,
    /// 文本输入的已提交 `value`。
    pub value: Option<String>,
    /// 复选框的 `checked` 或类型化按下状态的已提交值。
    pub checked: Option<bool>,
    /// 元素是否禁用；文本节点恒为 `false`。
    pub disabled: bool,
    /// 元素是否具有键盘可聚焦语义。
    pub focusable: bool,
    /// 已挂载的用户动作。
    pub actions: Vec<SnapshotAction>,
    /// 文本输入的本地编辑状态。
    pub edit: Option<TestEdit>,
    /// 已解析数据属性，保持声明顺序；角色、名称与状态不在其中。
    pub attrs: Vec<(String, String)>,
    /// 类型化样式声明的调试文本，保持声明顺序。
    pub styles: Vec<String>,
    /// 子节点，按呈现顺序。
    pub children: Vec<TestNode>,
}

/// 文本输入在一个投影帧中的编辑状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestEdit {
    /// 活动端（焦点）。
    pub caret: usize,
    /// 选择固定端。
    pub anchor: usize,
    /// 归一化选择区间。
    pub selection: Option<(usize, usize)>,
    /// IME preedit。
    pub preedit: Option<String>,
    /// 组合替换区间的字符范围。
    pub composition: Option<(usize, usize)>,
}

/// 窗口化 `For` 的行带元数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestBand {
    /// 跨快照稳定的行带键。
    pub key: u64,
    /// 顶端 spacer 的结构路径。
    pub top: Option<String>,
    /// 行带所属滚动容器的结构路径；窗口根为 `None`。
    pub container: Option<String>,
    /// 声明的统一行槽高度。
    pub row_height: Length,
    /// 当前已挂载的起始行。
    pub first_row: usize,
    /// 完整行数。
    pub total_rows: usize,
}

/// 已提交快照中每个元素的稳定结构路径。
pub(crate) fn node_paths(snapshot: &PresentationSnapshot) -> HashMap<NodeId, String> {
    fn walk(element: &SnapshotElement, parent: &str, paths: &mut HashMap<NodeId, String>) {
        for (index, node) in element.children().enumerate() {
            let path = format!("{parent}/{index}");
            if let SnapshotNode::Element(child) = node {
                paths.insert(child.id(), path.clone());
                walk(child, &path, paths);
            }
        }
    }
    let mut paths = HashMap::new();
    for (index, node) in snapshot.roots().iter().enumerate() {
        if let SnapshotNode::Element(element) = node {
            let path = format!("{index}");
            paths.insert(element.id(), path.clone());
            walk(element, &path, &mut paths);
        }
    }
    paths
}

impl TestTree {
    /// 从已提交快照构建结构投影。
    pub fn from_snapshot(snapshot: &PresentationSnapshot) -> Self {
        let mut paths = HashMap::new();
        let roots = project_nodes(snapshot.roots(), None, &mut paths);
        let focus = snapshot.focus().and_then(|node| paths.get(&node).cloned());
        let row_bands = snapshot
            .row_bands()
            .iter()
            .map(|band| TestBand {
                key: band.key(),
                top: paths.get(&band.top()).cloned(),
                container: band
                    .container()
                    .and_then(|container| paths.get(&container).cloned()),
                row_height: band.row_height(),
                first_row: band.first_row(),
                total_rows: band.total_rows(),
            })
            .collect();
        Self {
            revision: snapshot.revision(),
            roots,
            focus,
            row_bands,
        }
    }

    /// 按结构路径查找节点。
    pub fn find<'a>(&'a self, path: &str) -> Option<&'a TestNode> {
        fn find<'a>(nodes: &'a [TestNode], path: &str) -> Option<&'a TestNode> {
            for node in nodes {
                if node.path == path {
                    return Some(node);
                }
                if let Some(found) = find(&node.children, path) {
                    return Some(found);
                }
            }
            None
        }
        find(&self.roots, path)
    }

    /// 按 `label`（旧名 `aria:label`）查找第一个节点。
    pub fn find_label(&self, label: &str) -> Option<&TestNode> {
        self.nodes(label).into_iter().next()
    }

    /// 按 `label`（旧名 `aria:label`）收集全部节点，按呈现顺序。
    pub fn nodes<'a>(&'a self, label: &str) -> Vec<&'a TestNode> {
        fn collect<'a>(nodes: &'a [TestNode], label: &str, out: &mut Vec<&'a TestNode>) {
            for node in nodes {
                if node.label.as_deref() == Some(label) {
                    out.push(node);
                }
                collect(&node.children, label, out);
            }
        }
        let mut out = Vec::new();
        collect(&self.roots, label, &mut out);
        out
    }
}

fn project_nodes(
    nodes: &[SnapshotNode],
    parent: Option<&str>,
    paths: &mut HashMap<NodeId, String>,
) -> Vec<TestNode> {
    nodes
        .iter()
        .enumerate()
        .map(|(index, node)| project_node(node, parent, index, paths))
        .collect()
}

fn project_node(
    node: &SnapshotNode,
    parent: Option<&str>,
    index: usize,
    paths: &mut HashMap<NodeId, String>,
) -> TestNode {
    let path = parent.map_or_else(|| format!("{index}"), |parent| format!("{parent}/{index}"));
    match node {
        SnapshotNode::Element(element) => project_element(element, path, paths),
        SnapshotNode::Text(text) => TestNode {
            path: format!("{path}/#text"),
            tag: "#text",
            id: None,
            label: None,
            text: text.text().to_owned(),
            value: None,
            checked: None,
            disabled: false,
            focusable: false,
            actions: Vec::new(),
            edit: None,
            attrs: Vec::new(),
            styles: Vec::new(),
            children: Vec::new(),
        },
    }
}

fn project_element(
    element: &SnapshotElement,
    path: String,
    paths: &mut HashMap<NodeId, String>,
) -> TestNode {
    paths.insert(element.id(), path.clone());
    TestNode {
        path: path.clone(),
        tag: element.tag(),
        id: element
            .attr("id")
            .and_then(|attr| attr.value().as_text())
            .map(ToOwned::to_owned),
        label: element.label().map(ToOwned::to_owned),
        text: element.text(),
        value: element.text_value().map(ToOwned::to_owned),
        checked: element.toggle_state(),
        disabled: element.disabled(),
        focusable: element.semantics().focusable(),
        actions: element.semantics().actions().iter().collect(),
        edit: element.edit().map(|edit| TestEdit {
            caret: edit.caret(),
            anchor: edit.anchor(),
            selection: edit.selection(),
            preedit: edit.preedit().map(ToOwned::to_owned),
            composition: edit.composition(),
        }),
        attrs: element
            .attrs()
            .iter()
            .map(|attr| (attr.name().to_owned(), value_text(attr.value())))
            .collect(),
        styles: {
            let mut styles = Vec::new();
            if !element.style_set().is_empty() {
                styles.push(format!("{:?}", element.style_set()));
            }
            for decl in element.inline_decls() {
                styles.push(format!("{decl:?}"));
            }
            styles
        },
        children: element
            .children()
            .enumerate()
            .map(|(index, node)| project_node(node, Some(&path), index, paths))
            .collect(),
    }
}

fn value_text(value: &SnapshotValue) -> String {
    match value {
        SnapshotValue::StaticText(text) => (*text).to_owned(),
        SnapshotValue::SharedText(text) => text.to_string(),
        SnapshotValue::Bool(value) => value.to_string(),
        SnapshotValue::Icon(glyph) => glyph
            .name()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("icon:{:016x}", glyph.content_hash())),
        SnapshotValue::Image(handle) => format!("image:{:016x}", handle.id()),
    }
}
