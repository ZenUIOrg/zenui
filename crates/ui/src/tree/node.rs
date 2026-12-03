//! 树节点描述：稳定键、显示标签、可选图标、子节点与禁用标记。
//!
//! 节点只是挂载输入：组件在 setup 期把整棵树展开成前序的扁平槽位，之后
//! 所有可见行、焦点顺序与辅助功能层级都从同一份槽位与展开集合派生。
//! 节点的业务身份是键，不是下标或标签；键在整棵树内唯一。

use std::fmt;

/// 树的一个节点。
///
/// 键同时是选择值、展开键与 `on_expand`/`on_select` 回调里的业务身份；
/// 空键、空标签与重复键在挂载期以 [`MountError::Setup`] 拒绝。子节点顺序
/// 就是逻辑顺序，也是前序遍历与 typeahead 的匹配顺序。
///
/// ```rust,ignore
/// let files = TreeNode::new("src", "src")
///     .icon("folder")
///     .child(TreeNode::new("main", "main.rs").icon("file"));
/// ```
///
/// [`MountError::Setup`]: zenui_runtime::MountError::Setup
#[derive(Clone)]
pub struct TreeNode {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) icon: Option<String>,
    pub(crate) disabled: bool,
    pub(crate) children: Vec<TreeNode>,
}

impl TreeNode {
    /// 创建一个启用、无图标、无子节点的节点。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon: None,
            disabled: false,
            children: Vec::new(),
        }
    }

    /// 追加一个直接子节点；子节点按调用顺序排列。
    #[must_use]
    pub fn child(mut self, node: TreeNode) -> Self {
        self.children.push(node);
        self
    }

    /// 批量追加直接子节点；等价于按顺序逐个调用 [`Self::child`]。
    #[must_use]
    pub fn children(mut self, nodes: impl IntoIterator<Item = TreeNode>) -> Self {
        self.children.extend(nodes);
        self
    }

    /// 设置内建图标名称；空白名称按没有图标处理。
    #[must_use]
    pub fn icon(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        self.icon = (!name.trim().is_empty()).then_some(name);
        self
    }

    /// 设置禁用状态。
    ///
    /// 禁用沿子树向下传播：父节点禁用的后代行同样不可聚焦、不可选择、
    /// 不参与类型查找；禁用不改变已经展开的结构，也不取消已有选择。
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl fmt::Debug for TreeNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeNode")
            .field("key", &self.key)
            .field("label", &self.label)
            .field("icon", &self.icon)
            .field("disabled", &self.disabled)
            .field("children", &self.children.len())
            .finish()
    }
}
