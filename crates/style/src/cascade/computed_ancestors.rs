//! 沿继承链传播的容器祖先持久化栈与透明元数据包装器。
//!
//! 拆离自 `computed.rs` 以控制单文件体积；所有持久化链均采用严格迭代的 `Drop` / `PartialEq` / `Debug`，
//! 避免深层容器树上的 $O(D^2)$ 复制或递归栈溢出。

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use super::color_spaces::ExactColor;
use super::computed::{ContainerTypeVal, CustomProps, RegisteredProps};
use super::types::{ColorRgba, FixedPx, MathF64};
use super::value::CascadeSystemColor;

/// 仅供 `Inherited::from_parent` 沿树传播宿主/DOM/祖先元数据的通用内部包装器；
/// DOM 属性、容器实测尺寸、树节点标识与祖先快照链不属于本元素的 CSS 计算样式，因此在
/// [`super::computed::ComputedStyle`]（以及树游标在 [`super::computed::Inherited`] 上）的
/// `PartialEq`/`Eq` 比较中始终透明，而拆包后的语义字段仍保持全量结构比较敏感。
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PropagationCarrier<T>(pub(crate) T);

impl<T> PartialEq for PropagationCarrier<T> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<T> Eq for PropagationCarrier<T> {}

/// 持久化单向链表形式的祖先容器栈：每次容器压栈仅 $O(1)$ 分配单节点并共享前缀，
/// 且 `Drop`、`PartialEq` 与 `Debug` 均为严格迭代实现，消除深容器树上的 $O(D^2)$ 复制与递归栈溢出风险。
pub(crate) struct AncestorChain<T> {
    head: Option<Arc<AncestorChainNode<T>>>,
}

struct AncestorChainNode<T> {
    entry: T,
    prev: Option<Arc<Self>>,
}

impl<T> Drop for AncestorChainNode<T> {
    fn drop(&mut self) {
        let mut cur = self.prev.take();
        while let Some(arc) = cur {
            match Arc::try_unwrap(arc) {
                Ok(mut node) => cur = node.prev.take(),
                Err(_) => break,
            }
        }
    }
}

impl<T> Default for AncestorChain<T> {
    fn default() -> Self {
        Self { head: None }
    }
}

impl<T> Clone for AncestorChain<T> {
    fn clone(&self) -> Self {
        Self {
            head: self.head.clone(),
        }
    }
}

impl<T: PartialEq> PartialEq for AncestorChain<T> {
    fn eq(&self, other: &Self) -> bool {
        let mut a = self.head.as_ref();
        let mut b = other.head.as_ref();
        loop {
            match (a, b) {
                (None, None) => return true,
                (Some(na), Some(nb)) => {
                    if Arc::ptr_eq(na, nb) {
                        return true;
                    }
                    if na.entry != nb.entry {
                        return false;
                    }
                    a = na.prev.as_ref();
                    b = nb.prev.as_ref();
                }
                _ => return false,
            }
        }
    }
}

impl<T: Eq> Eq for AncestorChain<T> {}

impl<T: fmt::Debug> fmt::Debug for AncestorChain<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

pub(crate) struct AncestorChainIter<'a, T> {
    next: Option<&'a AncestorChainNode<T>>,
}

impl<'a, T> Iterator for AncestorChainIter<'a, T> {
    type Item = &'a T;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.next?;
        self.next = node.prev.as_deref();
        Some(&node.entry)
    }
}

impl<T> AncestorChain<T> {
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.head.is_none()
    }

    pub(crate) fn push(&self, entry: T) -> Self {
        Self {
            head: Some(Arc::new(AncestorChainNode {
                entry,
                prev: self.head.clone(),
            })),
        }
    }

    pub(crate) fn iter(&self) -> AncestorChainIter<'_, T> {
        AncestorChainIter {
            next: self.head.as_deref(),
        }
    }
}

/// 沿继承链传播的容器祖先字体度量（供 `@container` 内 `em`/`ex`/`ch`/`cap`/`ic`/`lh` 求值）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContainerFontMetrics {
    /// 容器包含轴类型。
    pub(crate) container_type: ContainerTypeVal,
    /// 可选空格分隔的 `container-name`。
    pub(crate) names: Option<Arc<str>>,
    /// 容器计算字号（定点像素）。
    pub(crate) font_size: FixedPx,
    /// 容器无损计算行高像素值。
    pub(crate) line_height_px: MathF64,
}

/// 沿继承链传播的已解析容器祖先条目（统一尺寸/具名容器查询、宿主实测尺寸与 CSS 显式重置优先级）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedContainerEntry {
    /// 容器最终生效的包含轴类型（CSS 显式 `container-type`/`container` 优先于宿主 `NodeFacts`）。
    pub(crate) container_type: ContainerTypeVal,
    /// 容器最终生效的空格分隔容器名列表（CSS 显式 `container-name`/`container` 优先于宿主 `NodeFacts`）。
    pub(crate) names: Option<Arc<str>>,
    /// 宿主实测容器尺寸（`None` 表示尚未测量；命中该容器时按规范停止向上回退并判为不匹配）。
    pub(crate) size: Option<(FixedPx, FixedPx)>,
    /// 容器字体度量（宿主显式 `container_font_size` 优先，否则取容器计算字号）。
    pub(crate) font_size: FixedPx,
    /// 容器无损计算行高像素值。
    pub(crate) line_height_px: MathF64,
    /// 该容器自身的外层内联尺寸容器基数（`None` 表示回退至小视口宽度）。
    pub(crate) outer_cq_w: Option<FixedPx>,
    /// 该容器自身的外层块轴尺寸容器基数（`None` 表示回退至小视口高度）。
    pub(crate) outer_cq_h: Option<FixedPx>,
}

/// 沿继承链传播的容器祖先样式查询快照（仅在祖先具备 `container-name` 或非 `normal` `container-type` 时分配）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContainerStyleSnapshot {
    /// 容器包含轴类型。
    pub(crate) container_type: ContainerTypeVal,
    /// 可选空格分隔的 `container-name`。
    pub(crate) names: Option<Arc<str>>,
    /// 容器自身可继承自定义属性（未注册 + `inherits: true` 已注册）。
    pub(crate) custom_props: Option<Arc<CustomProps>>,
    /// 容器自身全部已注册 `@property` 槽位（含 `inherits: false`）。
    pub(crate) slots: Option<Arc<RegisteredProps>>,
    /// 容器父级的自定义属性（用于求值 `style(--x: inherit)`）。
    pub(crate) parent_custom_props: Option<Arc<CustomProps>>,
    /// 容器父级的已注册 `@property` 槽位（用于求值非继承属性 `style(--x: inherit)`）。
    pub(crate) parent_slots: Option<Arc<RegisteredProps>>,
    /// 容器自身是否存在父元素（`:root` 为 `false`）。
    pub(crate) has_parent: bool,
    /// 容器计算字号（供 `style(--len: 2em)` 求值）。
    pub(crate) font_size: FixedPx,
    /// 容器无损计算行高像素值（供 `style(--len: 1lh)` 求值）。
    pub(crate) line_height_px: MathF64,
    /// 容器计算前景色（供 `style(--c: currentColor)` 求值）。
    pub(crate) color: ColorRgba,
    /// 容器非 sRGB `color` 文本。
    pub(crate) color_css: Option<Arc<str>>,
    /// 容器系统色身份。
    pub(crate) color_system: Option<CascadeSystemColor>,
    /// 容器无损精确色。
    pub(crate) color_exact: Option<ExactColor>,
    /// 容器计算 `color-scheme`（供 `style(--c: light-dark(...))` 求值）。
    pub(crate) color_scheme: Option<Arc<str>>,
    /// 容器自身的外层内联尺寸容器基数（`None` 表示回退至小视口宽度）。
    pub(crate) outer_cq_w: Option<FixedPx>,
    /// 容器自身的外层块轴尺寸容器基数（`None` 表示回退至小视口高度）。
    pub(crate) outer_cq_h: Option<FixedPx>,
    /// 容器自身属性快照（稀疏分配，供具名/尺寸祖先 `@container style(... attr(...))` 求值）。
    pub(crate) attrs: Option<Arc<BTreeMap<String, String>>>,
}
