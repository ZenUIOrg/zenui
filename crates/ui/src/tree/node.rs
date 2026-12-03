//! 树节点描述：稳定键、显示标签、可选图标、子节点、可勾选与延迟内容。
//!
//! 节点只是挂载输入：组件在 setup 期把整棵树展开成前序的扁平槽位，之后
//! 所有可见行、焦点顺序与辅助功能层级都从同一份槽位与展开集合派生。
//! 节点的业务身份是键，不是下标或标签；键在整棵树内唯一。

/// 延迟加载的子节点状态。
///
/// 延迟节点在挂载期只声明它当前处于加载中、已就绪还是失败：
/// - [`Loading`](Self::Loading) 展开时显示一行禁用的加载状态；
/// - [`Failed`](Self::Failed) 展开时显示错误文本；
/// - [`Ready`](Self::Ready) 的子节点与静态子节点等价。
///
/// 异步数据到达后应用用受控的展开/选择/勾选读源重建树；本轮值不会被
/// 组件偷偷改写，因此可见行与辅助功能树始终来自一份已提交输入。
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TreeChildren {
    /// 子节点正在加载；展开时显示加载状态行。
    Loading,
    /// 子节点已就绪。
    Ready(Vec<TreeNode>),
    /// 加载失败；展开时显示这条错误文本（空白时使用选项的默认错误文本）。
    Failed(String),
}

impl From<Vec<TreeNode>> for TreeChildren {
    fn from(children: Vec<TreeNode>) -> Self {
        Self::Ready(children)
    }
}

impl From<&[TreeNode]> for TreeChildren {
    fn from(children: &[TreeNode]) -> Self {
        Self::Ready(children.to_vec())
    }
}

/// 树的一个节点。
///
/// 键同时是选择值、展开键、勾选键与 `on_expand`/`on_select`/`on_check`
/// 回调里的业务身份；空键、空标签与重复键在挂载期以
/// [`MountError::Setup`] 拒绝。子节点顺序就是逻辑顺序，也是前序遍历与
/// typeahead 的匹配顺序。
///
/// ```rust,ignore
/// let files = TreeNode::new("src", "src")
///     .icon("folder")
///     .child(TreeNode::new("main", "main.rs").icon("file"));
/// ```
///
/// [`MountError::Setup`]: zenui_runtime::MountError::Setup
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub(crate) key: String,
    pub(crate) label: String,
    pub(crate) icon: Option<String>,
    pub(crate) disabled: bool,
    pub(crate) checkable: bool,
    pub(crate) children: Vec<TreeNode>,
    pub(crate) lazy: Option<TreeChildren>,
}

impl TreeNode {
    /// 创建一个启用、无图标、无子节点、不可勾选的节点。
    pub fn new(key: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon: None,
            disabled: false,
            checkable: false,
            children: Vec::new(),
            lazy: None,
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

    /// 标记可勾选。
    ///
    /// 只有可勾选节点拥有复选框；父节点的勾选状态由可勾选子树派生：
    /// 全部选中为选中，部分选中为部分选中，没有选中为未选中。
    #[must_use]
    pub fn checkable(mut self, checkable: bool) -> Self {
        self.checkable = checkable;
        self
    }

    /// 声明延迟内容；覆盖先前收集的静态子节点。
    #[must_use]
    pub fn lazy(mut self, children: impl Into<TreeChildren>) -> Self {
        let children = children.into();
        self.children = match &children {
            TreeChildren::Ready(nodes) => nodes.clone(),
            TreeChildren::Loading | TreeChildren::Failed(_) => Vec::new(),
        };
        self.lazy = Some(children);
        self
    }
}
