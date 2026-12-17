//! 同级 z 排序、窗口 overlay 层的提升与锚点 overlay 栈。
//!
//! 绘制顺序是逻辑树的递归先序：同一层内每个元素的子树保持连续，兄弟按
//! `(z-index, 声明顺序)` 升序发射。未声明 z-index 的元素参与同级 0 层；
//! 声明值只在同一父级的兄弟之间比较，因此子树的层叠是局部的。
//!
//! 窗口 overlay 层有两类根：`SceneEnv::with_overlay_roots` 标记的页面子树
//! （逻辑树位置、布局与辅助功能顺序不变，只把整棵子树推迟到页面内容之后
//! 发射）与 `overlay` intrinsic（子树脱离页面流，由锚点放置决定矩形）。
//! 两类根一起按 `(z-index, 快照逻辑顺序)` 排序；intrinsic overlay 的嵌套
//! 子 overlay 总是在父 overlay 之后发射，保持栈顺序。绘制、命中与 damage
//! 都读取这一份最终顺序；辅助功能树仍按快照逻辑顺序发布。

use std::collections::{HashMap, HashSet};

use taffy::NodeId as TaffyNodeId;
use zenui_presentation::{NodeId, PresentationSnapshot, SnapshotNode};

use crate::SceneError;
use crate::layout::geometry::{Point, Rect};
use crate::layout::layout_error;

use super::build::Kind;
use super::interaction::SceneEnv;
use super::motion::PaintMatrix;
use super::overlay::OverlaySpec;
use super::retained::RetainedLayout;

/// 一个元素最终进入的窗口层。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SceneLayer {
    /// 页面内容层：正常流、绝对定位与 z-index 元素都在这一层。
    Content,
    /// 窗口 overlay 层；绘制在页面内容之后，命中在页面内容之前。
    Overlay,
}

/// 一个被提升到 overlay 层、等待页面内容发射完的页面根。
pub(super) struct PendingOverlay {
    pub(super) id: NodeId,
    pub(super) node: TaffyNodeId,
    pub(super) origin: Point,
    pub(super) content_origin: Point,
    /// overlay 层是独立的命中根；单元之间不再穿透到页面祖先。
    pub(super) parent: Option<NodeId>,
    /// 提升前实际生效的祖先裁剪；环境标记的 overlay 根保持页面裁剪。
    pub(super) clip: Rect,
    /// 提升前在世界绘制坐标系下实际生效的祖先裁剪（无变换祖先时与 `clip` 相同）。
    pub(super) paint_clip: Rect,
    /// 提升前已合成的祖先绘制变换；提升只改变发射顺序，不丢弃绘制效果。
    pub(super) ancestor: PaintMatrix,
}

/// overlay 层里的一个发射单元；嵌套单元在父单元之后发射。
pub(super) struct LiftedRoot {
    pub(super) id: NodeId,
    pub(super) node: TaffyNodeId,
    /// `true` 是 `overlay` intrinsic；`false` 是环境标记的页面子树。
    pub(super) intrinsic: bool,
    pub(super) children: Vec<LiftedRoot>,
}

/// 本次构建的层叠输入：环境 overlay 根、逻辑序与待发射的 overlay 栈。
pub(super) struct Stacking {
    overlay_roots: HashSet<NodeId>,
    pending: Vec<PendingOverlay>,
    units: Vec<LiftedRoot>,
    /// 关闭的 `overlay` 子树里的全部元素身份。
    ///
    /// 这些元素仍在已提交快照里，但本帧不参与布局与绘制；锚点事实据此把
    /// “存在但被关闭子树隐藏”和“节点身份不存在”区分开。
    hidden: HashSet<NodeId>,
}

impl Stacking {
    /// 收集 overlay 根并建立发射顺序。
    ///
    /// 关闭的 `overlay` 子树整体跳过，包括其中的嵌套 overlay 与环境标记
    /// 根；`overlay` 子树的嵌套根总是排在父根之后。
    pub(super) fn new(
        snapshot: &PresentationSnapshot,
        env: &SceneEnv,
        layout: &RetainedLayout,
    ) -> Result<Self, SceneError> {
        let overlay_roots: HashSet<NodeId> = env.overlay_roots().iter().copied().collect();
        // 没有 lifted 根时不做任何索引或遍历：普通页面保持 B02 之前的构建成本。
        let has_intrinsic = snapshot
            .elements()
            .any(|element| element.tag() == "overlay");
        if overlay_roots.is_empty() && !has_intrinsic {
            let mut hidden = HashSet::new();
            if layout.cascade.is_active() {
                for root in snapshot.roots() {
                    if let SnapshotNode::Element(element) = root {
                        collect_display_none_hidden(element, layout, &mut hidden);
                    }
                }
            }
            return Ok(Self {
                overlay_roots,
                pending: Vec::new(),
                units: Vec::new(),
                hidden,
            });
        }
        let logical_order = build_paint_order(snapshot, layout);
        let mut units = Vec::new();
        let mut hidden = HashSet::new();
        for root in snapshot.roots() {
            if let SnapshotNode::Element(element) = root {
                collect(
                    element,
                    true,
                    false,
                    &overlay_roots,
                    layout,
                    &logical_order,
                    &mut units,
                    &mut hidden,
                )?;
            }
        }
        sort_units(&mut units, layout, &logical_order);
        Ok(Self {
            overlay_roots,
            pending: Vec::new(),
            units,
            hidden,
        })
    }

    /// 关闭的 overlay 子树里的元素身份；事实取样用它区分隐藏与不存在。
    pub(super) fn take_hidden(&mut self) -> HashSet<NodeId> {
        std::mem::take(&mut self.hidden)
    }

    /// 元素是否是环境标记的 overlay 根；发射页面内容时据此推迟子树。
    pub(super) fn is_overlay_root(&self, id: NodeId) -> bool {
        self.overlay_roots.contains(&id)
    }

    /// 记下一个推迟到 overlay 层发射的页面根。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn defer(
        &mut self,
        node: TaffyNodeId,
        origin: Point,
        content_origin: Point,
        id: NodeId,
        clip: Rect,
        paint_clip: Rect,
        ancestor: PaintMatrix,
    ) {
        self.pending.push(PendingOverlay {
            id,
            node,
            origin,
            content_origin,
            parent: None,
            clip,
            paint_clip,
            ancestor,
        });
    }

    /// 取出本次构建的 overlay 栈。
    pub(super) fn take_units(&mut self) -> Vec<LiftedRoot> {
        std::mem::take(&mut self.units)
    }

    /// 本次构建实际打开的全部 intrinsic overlay 根及其布局节点。
    ///
    /// 只包含 `overlay` intrinsic；环境标记的页面根是页面子树，不参与进出场
    /// 动画。嵌套 overlay 按父单元之后收集，与发射顺序一致。
    pub(super) fn intrinsic_roots(&self) -> Vec<(NodeId, TaffyNodeId)> {
        fn collect(unit: &LiftedRoot, out: &mut Vec<(NodeId, TaffyNodeId)>) {
            if unit.intrinsic {
                out.push((unit.id, unit.node));
            }
            for child in &unit.children {
                collect(child, out);
            }
        }
        let mut roots = Vec::new();
        for unit in &self.units {
            collect(unit, &mut roots);
        }
        roots
    }

    /// 取出页面内容里被推迟的环境 overlay 根，供发射阶段查回原点。
    pub(super) fn take_pending(&mut self) -> Vec<PendingOverlay> {
        std::mem::take(&mut self.pending)
    }
}

/// 递归收集一个快照节点的 lifted 子树。
///
/// `inside_unit` 表示当前节点已在某个 lifted 单元内部：环境标记根在单元内部
/// 不再单独提升（B02 语义），而 intrinsic overlay 总是作为独立单元发射。
#[allow(clippy::too_many_arguments)]
fn collect(
    element: &zenui_presentation::SnapshotElement,
    ancestors_open: bool,
    inside_unit: bool,
    overlay_roots: &HashSet<NodeId>,
    layout: &RetainedLayout,
    logical_order: &HashMap<NodeId, u64>,
    out: &mut Vec<LiftedRoot>,
    hidden: &mut HashSet<NodeId>,
) -> Result<(), SceneError> {
    if layout
        .element_node(element.id())
        .is_some_and(|node| layout.is_node_display_none(node))
    {
        collect_hidden(element, hidden);
        return Ok(());
    }
    if element.tag() == "overlay" {
        let open = ancestors_open && OverlaySpec::open_of(element)?;
        if !open {
            collect_hidden(element, hidden);
            return Ok(());
        }
        let node = layout
            .element_node(element.id())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay element has no retained layout node"),
            })?;
        let mut children = Vec::new();
        for child in element.children() {
            if let SnapshotNode::Element(child) = child {
                collect(
                    child,
                    true,
                    true,
                    overlay_roots,
                    layout,
                    logical_order,
                    &mut children,
                    hidden,
                )?;
            }
        }
        sort_units(&mut children, layout, logical_order);
        out.push(LiftedRoot {
            id: element.id(),
            node,
            intrinsic: true,
            children,
        });
        return Ok(());
    }
    if overlay_roots.contains(&element.id()) && !inside_unit {
        let node = layout
            .element_node(element.id())
            .ok_or_else(|| SceneError::Layout {
                message: String::from("an overlay root has no retained layout node"),
            })?;
        let mut children = Vec::new();
        for child in element.children() {
            if let SnapshotNode::Element(child) = child {
                collect(
                    child,
                    ancestors_open,
                    true,
                    overlay_roots,
                    layout,
                    logical_order,
                    &mut children,
                    hidden,
                )?;
            }
        }
        sort_units(&mut children, layout, logical_order);
        out.push(LiftedRoot {
            id: element.id(),
            node,
            intrinsic: false,
            children,
        });
        return Ok(());
    }
    for child in element.children() {
        if let SnapshotNode::Element(child) = child {
            collect(
                child,
                ancestors_open,
                inside_unit,
                overlay_roots,
                layout,
                logical_order,
                out,
                hidden,
            )?;
        }
    }
    Ok(())
}

/// 收集一个关闭 overlay 子树里的全部元素身份（含根）。
fn collect_display_none_hidden(
    element: &zenui_presentation::SnapshotElement,
    layout: &RetainedLayout,
    hidden: &mut HashSet<NodeId>,
) {
    if layout
        .element_node(element.id())
        .is_some_and(|node| layout.is_node_display_none(node))
    {
        collect_hidden(element, hidden);
        return;
    }
    for child in element.children() {
        if let SnapshotNode::Element(child) = child {
            collect_display_none_hidden(child, layout, hidden);
        }
    }
}

fn collect_hidden(element: &zenui_presentation::SnapshotElement, hidden: &mut HashSet<NodeId>) {
    hidden.insert(element.id());
    for child in element.children() {
        if let SnapshotNode::Element(child) = child {
            collect_hidden(child, hidden);
        }
    }
}

/// 按绘制树有效子序为每个元素分配单调序号：Flex/Grid 容器内的流内子项按 `(order, DOM 序)` 稳定重排，
/// 脱离正常流的子项与普通容器保持声明顺序；用于同级提升 overlay 单元的稳定排序。
fn build_paint_order(
    snapshot: &PresentationSnapshot,
    layout: &RetainedLayout,
) -> HashMap<NodeId, u64> {
    fn walk(
        element: &zenui_presentation::SnapshotElement,
        layout: &RetainedLayout,
        next: &mut u64,
        out: &mut HashMap<NodeId, u64>,
    ) {
        out.insert(element.id(), *next);
        *next += 1;
        let reorderable = layout
            .element_node(element.id())
            .and_then(|node| layout.meta.get(&node))
            .and_then(|meta| meta.style.as_ref())
            .is_some_and(|s| {
                matches!(
                    s.display,
                    taffy::prelude::Display::Flex | taffy::prelude::Display::Grid
                )
            });
        if !reorderable {
            for child in element.children() {
                if let SnapshotNode::Element(child_el) = child {
                    walk(child_el, layout, next, out);
                }
            }
            return;
        }
        let mut children: Vec<(i32, usize, &zenui_presentation::SnapshotElement)> = element
            .children()
            .enumerate()
            .filter_map(|(idx, child)| {
                let SnapshotNode::Element(child_el) = child else {
                    return None;
                };
                let order = if child_el.tag() == "overlay" {
                    0
                } else {
                    layout
                        .element_node(child_el.id())
                        .and_then(|node| layout.meta.get(&node))
                        .map_or(0, |meta| {
                            if meta
                                .style
                                .as_ref()
                                .is_some_and(|s| s.position.is_out_of_flow())
                            {
                                0
                            } else {
                                meta.order
                            }
                        })
                };
                Some((order, idx, child_el))
            })
            .collect();
        children.sort_by_key(|(order, idx, _)| (*order, *idx));
        for (_, _, child_el) in children {
            walk(child_el, layout, next, out);
        }
    }

    let mut out = HashMap::new();
    let mut next = 0_u64;
    for root in snapshot.roots() {
        if let SnapshotNode::Element(element) = root {
            walk(element, layout, &mut next, &mut out);
        }
    }
    out
}

fn sort_units(
    units: &mut [LiftedRoot],
    layout: &RetainedLayout,
    logical_order: &HashMap<NodeId, u64>,
) {
    units.sort_by_key(|unit| {
        (
            z_index_of(layout, unit.node),
            logical_order.get(&unit.id).copied().unwrap_or(u64::MAX),
        )
    });
}

/// 一个节点的同级绘制顺序：只含元素子节点，z-index 升序，同值保持声明顺序。
///
/// 文本子节点随父元素一起绘制，不单独排序。排序只改变发射顺序，不改变
/// Taffy 的布局输入或子节点顺序。
pub(super) fn paint_children(
    layout: &RetainedLayout,
    node: TaffyNodeId,
) -> Result<Vec<TaffyNodeId>, SceneError> {
    let children = layout.tree.layout_children(node).map_err(layout_error)?;
    let mut elements: Vec<(i32, usize, TaffyNodeId)> = children
        .iter()
        .enumerate()
        .filter_map(|(index, child)| {
            let meta = layout.meta.get(child)?;
            let Kind::Element(_) = meta.kind else {
                return None;
            };
            if meta
                .style
                .as_ref()
                .is_some_and(|s| s.display == taffy::prelude::Display::None)
            {
                return None;
            }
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
