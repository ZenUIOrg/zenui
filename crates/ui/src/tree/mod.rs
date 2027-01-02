//! `Tree`：层级树的展开/折叠、单选、键盘与滚动显露。
//!
//! 组件把 C08 的 disclosure、C03 的 roving/typeahead 与 C04 的选择模型
//! 组合进一棵扁平挂载的可见行树：
//!
//! - 可见行只从静态前序槽位与展开键集合派生，不保存第二份扁平列表；
//!   收起子树不挂载行元素，因此没有焦点目标、命中与辅助功能节点。
//! - 焦点由 C03 拥有：组内唯一 tab stop、方向键移动、Home/End 与
//!   typeahead 都在可见行上工作并跳过禁用节点。
//! - 选择由 C04 拥有：单选、稳定键、受控提案与辅助技术 `SelectionItem`
//!   写入走同一条过渡；树是 UIA Tree/TreeItem 与 Selection 容器。
//! - 展开值由 C08 拥有：多开、禁用门与受控同步在行为内闭合。`expanded`
//!   受控读源是唯一权威，行可见性与展开语义直接读它，因此父级在其它
//!   turn 的写入也会立即收敛。
//!
//! 键盘策略：`Down`/`Up` 在可见行间移动并把选择带到新行（单选树的
//! “选择跟随焦点”）；`Home`/`End` 到首/末可见行；`Right` 展开折叠节点，
//! 已展开时进入第一个子节点；`Left` 收起展开节点，否则移到父节点；
//! `Enter`/`Space` 选择当前行，不切换展开；可打印字符在**全部可见行**上
//! 做前缀 typeahead（不是仅兄弟节点）。指针单击选择，双击切换展开。
//!
//! 收起一个包住当前焦点或选择的子树时，焦点与选择移到被收起的节点：被
//! 隐藏的行不再存在，辅助技术树也只保留可见行。
//!
//! ```rust,ignore
//! let expanded = signal(vec!["src".to_owned()]);
//! let selected = signal(vec!["main".to_owned()]);
//! view! {
//!     <Tree
//!         nodes={vec![
//!             TreeNode::new("src", "src").icon(zenui::icons::FOLDER).child(
//!                 TreeNode::new("main", "main.rs").icon(zenui::icons::FILE),
//!             ),
//!             TreeNode::new("readme", "README").icon(zenui::icons::FILE),
//!         ]}
//!         expanded={expanded}
//!         selected={selected}
//!         label="Files"
//!         options={TreeOptions::default()}
//!         on_expand={move |keys: &[String], _details| expanded.set(keys.to_vec())}
//!         on_select={move |keys: Vec<String>, _details| selected.set(keys)}
//!     />
//! }
//! ```

mod controller;
mod node;
mod options;
mod render;
mod styles;

#[cfg(test)]
mod tests;

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

pub use node::{TreeChildren, TreeNode};
pub use options::{
    TreeCheckHandler, TreeChecked, TreeExpandHandler, TreeExpansion, TreeOptions,
    TreeSelectHandler, TreeSelection,
};

/// 一棵可见行驱动的层级树。
///
/// `nodes` 是静态挂载输入；`expanded` 与 `selected` 同时接受非受控初值和
/// 受控 `Signal`/`Memo`。树根是有界视口的滚动容器（`options.max_height`），
/// 行高由 `options.row_height` 固定；焦点与辅助技术选择会把目标行显露到
/// 视口内。空键、空标签与重复键在挂载期拒绝。
///
/// # Errors
///
/// 节点键为空或重复、标签为空，或行为宿主不可用时返回
/// [`MountError::Setup`](zenui_runtime::MountError::Setup)。
#[component(root = ::zenui_runtime)]
pub fn Tree(
    nodes: Vec<TreeNode>,
    expanded: impl Into<TreeExpansion>,
    selected: impl Into<TreeSelection>,
    label: impl Into<Read<String>>,
    options: TreeOptions,
    on_expand: impl Into<TreeExpandHandler>,
    on_select: impl Into<TreeSelectHandler>,
) -> MountResult<MountPlan> {
    let inner = controller::TreeInner::mount(
        nodes,
        expanded.into(),
        selected.into(),
        label.into(),
        options,
        on_expand.into(),
        on_select.into(),
    )?;
    Ok(MountPlan::new(vec![render::tree_plan(&inner)]))
}
