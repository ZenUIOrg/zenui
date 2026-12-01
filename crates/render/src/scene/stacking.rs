//! 同级 z 排序与窗口 overlay 层的提升。
//!
//! 绘制顺序是逻辑树的递归先序：同一层内每个元素的子树保持连续，兄弟按
//! `(z-index, 声明顺序)` 升序发射。未声明 z-index 的元素参与同级 0 层；
//! 声明值只在同一父级的兄弟之间比较，因此子树的层叠是局部的。声明任何
//! z-index 的元素同时建立自己的层叠上下文：它的子树作为一个绘制单元出现
//! 在它的槽位，内部的值不会把该单元抬到父级的下一个兄弟之上。
//!
//! overlay 根不属于页面内容层：它在逻辑树中的位置、布局与辅助功能顺序
//! 不变，只把整棵子树推迟到页面内容之后发射。绘制、命中与 damage 都读取
//! 这同一份最终顺序。

use std::collections::{HashMap, HashSet};

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationSnapshot};

use crate::SceneError;
use crate::layout::geometry::Point;
use crate::layout::layout_error;

use super::build::Kind;
use super::interaction::SceneEnv;
use super::retained::RetainedLayout;

/// 一个元素最终进入的窗口层。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SceneLayer {
    /// 页面内容层：正常流、绝对定位与 z-index 元素都在这一层。
    Content,
    /// 窗口 overlay 层；绘制在页面内容之后，命中在页面内容之前。
    Overlay,
}

/// 一个被提升到 overlay 层、等待页面内容发射完的根。
pub(super) struct PendingOverlay {
    pub(super) node: TaffyNodeId,
    pub(super) origin: Point,
    pub(super) content_origin: Point,
    /// 逻辑父元素；overlay 层发射时仍保留命中路径的祖先关系。
    pub(super) parent: Option<NodeId>,
    z_index: i32,
    logical_index: u64,
}

/// 本次构建的层叠输入：overlay 根集合、快照逻辑序与待发射的 overlay 根。
pub(super) struct Stacking {
    overlay_roots: HashSet<NodeId>,
    logical_order: HashMap<NodeId, u64>,
    pending: Vec<PendingOverlay>,
}

impl Stacking {
    pub(super) fn new(snapshot: &PresentationSnapshot, env: &SceneEnv) -> Self {
        let overlay_roots: HashSet<NodeId> = env.overlay_roots().iter().copied().collect();
        // 层内同 z 的 overlay 根按快照先序（声明的逻辑顺序）稳定排序，
        // 与内容层采用的兄弟绘制顺序无关；没有 overlay 根时不建立索引。
        let logical_order = if overlay_roots.is_empty() {
            HashMap::new()
        } else {
            snapshot
                .elements()
                .enumerate()
                .map(|(index, element)| (element.id(), index as u64))
                .collect()
        };
        Self {
            overlay_roots,
            logical_order,
            pending: Vec::new(),
        }
    }

    pub(super) fn is_overlay_root(&self, id: NodeId) -> bool {
        self.overlay_roots.contains(&id)
    }

    /// 记下一个推迟到 overlay 层发射的根；它的子树不再进入页面内容层。
    pub(super) fn defer(
        &mut self,
        node: TaffyNodeId,
        origin: Point,
        content_origin: Point,
        parent: Option<NodeId>,
        z_index: i32,
        id: NodeId,
    ) {
        self.pending.push(PendingOverlay {
            node,
            origin,
            content_origin,
            parent,
            z_index,
            logical_index: self.logical_order.get(&id).copied().unwrap_or(u64::MAX),
        });
    }

    /// 取出待发射的 overlay 根，按层内 z 与快照逻辑顺序排序。
    ///
    /// overlay 层是顶层 stacking context：层内值只和同层根比较，页面内容层
    /// 的任何 z 值都不会越过层边界。
    pub(super) fn take_pending(&mut self) -> Vec<PendingOverlay> {
        let mut pending = std::mem::take(&mut self.pending);
        pending.sort_by_key(|overlay| (overlay.z_index, overlay.logical_index));
        pending
    }
}

/// 一个节点的同级绘制顺序：只含元素子节点，z-index 升序，同值保持声明顺序。
///
/// 文本子节点随父元素一起绘制，不单独排序。排序只改变发射顺序，不改变
/// Taffy 的布局输入或子节点顺序。
pub(super) fn paint_children(
    layout: &RetainedLayout,
    node: TaffyNodeId,
) -> Result<Vec<TaffyNodeId>, SceneError> {
    let children = layout.tree.children(node).map_err(layout_error)?;
    let mut elements: Vec<(i32, usize, TaffyNodeId)> = children
        .iter()
        .enumerate()
        .filter_map(|(index, child)| {
            let meta = layout.meta.get(child)?;
            let Kind::Element(_) = meta.kind else {
                return None;
            };
            Some((z_index_of(layout, *child), index, *child))
        })
        .collect();
    elements.sort_by_key(|(z_index, index, _)| (*z_index, *index));
    Ok(elements.into_iter().map(|(_, _, child)| child).collect())
}

/// 一个元素的显式 z-index；未声明按 0 参与同级排序。
pub(super) fn z_index_of(layout: &RetainedLayout, node: TaffyNodeId) -> i32 {
    layout
        .meta
        .get(&node)
        .and_then(|meta| meta.resolved)
        .and_then(|resolved| resolved.z_index())
        .unwrap_or(0)
}
