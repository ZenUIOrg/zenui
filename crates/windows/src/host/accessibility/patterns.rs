//! Selection、ExpandCollapse 与 RangeValue 的 UIA provider。
//!
//! Pattern 的存在性只来自发布树的类型化语义：`selected`、`multi-selectable`、
//! `required`、`expanded` 与已提交的数值范围（`value`、`value-min`、
//! `value-max`、`value-step`、`read-only`）。写操作在 provider 线程只读
//! 当前发布并排队，UI 线程按最新快照重验后派发 `change`/`input`；provider
//! 从不修改界面，也不保存第二份选择或范围状态。
//!
//! 单选容器的 SelectionItem 支持 `Select`；`AddToSelection` 与
//! `RemoveFromSelection` 只在最近的选择容器声明 `multi-selectable={true}`
//! 时可用，否则返回 `UIA_E_NOTSUPPORTED`。表格把选择项放在行下的单元格里，
//! 因此容器沿祖先链解析，选择集合收集容器拥有的后代项。RangeValue 只有挂载 `input` 处理器
//! 且未声明 `read-only` 时才可写。

use std::sync::Weak;

use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement};
use windows::Win32::System::Variant::VT_UNKNOWN;
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState, IExpandCollapseProvider, IExpandCollapseProvider_Impl,
    IRangeValueProvider, IRangeValueProvider_Impl, IRawElementProviderSimple,
    ISelectionItemProvider, ISelectionItemProvider_Impl, ISelectionProvider,
    ISelectionProvider_Impl,
};
use windows::core::{BOOL, Error, IUnknown, Interface, Result as WinResult, implement};
use zenui_presentation::{NodeId, SnapshotAction};

use super::{
    AccessibilityTree, AccessibleNode, ProviderKey, SelectionOperation, UiAction,
    WindowAccessibility, ZenProvider, available_node, element_not_available, expand_collapse_state,
    not_supported, resolve_node,
};

/// 构造 SelectionItem pattern provider。
pub(super) fn selection_item_provider(
    window: Weak<WindowAccessibility>,
    node: NodeId,
) -> ISelectionItemProvider {
    SelectionItemPattern { window, node }.into()
}

/// 构造 Selection pattern provider；节点必须仍是选择容器。
pub(super) fn selection_provider(
    window: Weak<WindowAccessibility>,
    node: NodeId,
) -> ISelectionProvider {
    SelectionPattern { window, node }.into()
}

/// 构造 ExpandCollapse pattern provider。
pub(super) fn expand_collapse_provider(
    window: Weak<WindowAccessibility>,
    node: NodeId,
) -> IExpandCollapseProvider {
    ExpandCollapsePattern { window, node }.into()
}

/// 构造 RangeValue pattern provider。
pub(super) fn range_value_provider(
    window: Weak<WindowAccessibility>,
    node: NodeId,
) -> IRangeValueProvider {
    RangeValuePattern { window, node }.into()
}

/// 最近的选择容器下标；单元格可以隔着表格行找到网格容器。
fn selection_container_index(tree: &AccessibilityTree, index: usize) -> Option<usize> {
    let mut current = tree.parent_index(index);
    while let Some(parent) = current {
        let node = tree.node_at(parent)?;
        if node.is_selection_container() {
            return Some(parent);
        }
        current = tree.parent_index(parent);
    }
    None
}

/// 最近的选择容器 Node ID。
fn selection_container(tree: &AccessibilityTree, index: usize) -> Option<NodeId> {
    let index = selection_container_index(tree, index)?;
    tree.node_at(index).and_then(AccessibleNode::node_id)
}

/// 最近的选择容器是否声明了多选。
fn container_multi_selectable(tree: &AccessibilityTree, index: usize) -> bool {
    selection_container_index(tree, index)
        .and_then(|index| tree.node_at(index))
        .is_some_and(|container| container.multi_selectable() == Some(true))
}

/// 容器里除目标项外是否还有已选中的项（含行下的单元格）。
///
/// `Select` 在目标已选中时也要排队，才能执行排他清理。
fn has_other_selected_item(tree: &AccessibilityTree, index: usize) -> bool {
    let Some(container) = selection_container_index(tree, index) else {
        return false;
    };
    tree.selection_item_indices(container)
        .into_iter()
        .any(|item| {
            item != index
                && tree
                    .node_at(item)
                    .is_some_and(|node| node.selected() == Some(true))
        })
}

/// SelectionItem 的公共写前检查；不可写的 pattern 方法返回不支持。
fn enqueue_selection(
    window: &Weak<WindowAccessibility>,
    node_id: NodeId,
    operation: SelectionOperation,
) -> WinResult<()> {
    let (window, tree, index) = available_node(window, node_id)?;
    let node = tree.node_at(index).ok_or_else(element_not_available)?;
    if node.selected().is_none() || !node.has_action(SnapshotAction::Change) || node.is_read_only()
    {
        return Err(not_supported());
    }
    if operation.needs_multiple() && !container_multi_selectable(&tree, index) {
        return Err(not_supported());
    }
    if node.selected() == Some(operation.desired()) {
        // 已选中的 Select 仍需排队：它要清掉容器里其它仍选中的项。
        let exclusive_clear =
            operation == SelectionOperation::Select && has_other_selected_item(&tree, index);
        if !exclusive_clear {
            return Ok(());
        }
    }
    let container = selection_container(&tree, index);
    if !window.enqueue_node(UiAction::SelectItem {
        node: node_id,
        container,
        operation,
    }) {
        return Err(element_not_available());
    }
    Ok(())
}

/// `selected` 状态的 SelectionItem。
#[implement(ISelectionItemProvider)]
struct SelectionItemPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl ISelectionItemProvider_Impl for SelectionItemPattern_Impl {
    fn Select(&self) -> WinResult<()> {
        enqueue_selection(&self.window, self.node, SelectionOperation::Select)
    }

    fn AddToSelection(&self) -> WinResult<()> {
        enqueue_selection(&self.window, self.node, SelectionOperation::Add)
    }

    fn RemoveFromSelection(&self) -> WinResult<()> {
        enqueue_selection(&self.window, self.node, SelectionOperation::Remove)
    }

    fn IsSelected(&self) -> WinResult<BOOL> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let selected = node.selected().ok_or_else(not_supported)?;
        Ok(BOOL::from(selected))
    }

    fn SelectionContainer(&self) -> WinResult<IRawElementProviderSimple> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let container = selection_container(&tree, index).ok_or_else(not_supported)?;
        Ok(ZenProvider {
            window: self.window.clone(),
            key: ProviderKey::Node(container),
        }
        .into())
    }
}

/// 直接子节点声明了 `selected` 的容器。
#[implement(ISelectionProvider)]
struct SelectionPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl ISelectionProvider_Impl for SelectionPattern_Impl {
    fn GetSelection(&self) -> WinResult<*mut SAFEARRAY> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.is_selection_container() {
            return Err(not_supported());
        }
        let mut selected = Vec::new();
        for item in tree.selection_item_indices(index) {
            let Some(item) = tree.node_at(item) else {
                continue;
            };
            if item.selected() != Some(true) {
                continue;
            }
            let Some(id) = item.node_id() else {
                continue;
            };
            let provider: IRawElementProviderSimple = ZenProvider {
                window: self.window.clone(),
                key: ProviderKey::Node(id),
            }
            .into();
            // 单个 QI 失败不应静默返回不完整的选择集合。
            selected.push(
                provider
                    .cast::<IUnknown>()
                    .map_err(|_| element_not_available())?,
            );
        }
        safe_array_unknown(&selected)
    }

    fn CanSelectMultiple(&self) -> WinResult<BOOL> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.is_selection_container() {
            return Err(not_supported());
        }
        Ok(BOOL::from(node.multi_selectable() == Some(true)))
    }

    fn IsSelectionRequired(&self) -> WinResult<BOOL> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if !node.is_selection_container() {
            return Err(not_supported());
        }
        Ok(BOOL::from(node.required()))
    }
}

/// `expanded` 状态的 ExpandCollapse。
#[implement(IExpandCollapseProvider)]
struct ExpandCollapsePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl ExpandCollapsePattern_Impl {
    fn enqueue(&self, expanded: bool) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if node.expanded().is_none() || !node.has_action(SnapshotAction::Change) {
            return Err(not_supported());
        }
        // 目标状态已经成立时成功返回，不派发反向的 toggle。
        if node.expanded() == Some(expanded) {
            return Ok(());
        }
        if !window.enqueue_node(UiAction::ExpandCollapse {
            node: self.node,
            expanded,
        }) {
            return Err(element_not_available());
        }
        Ok(())
    }
}

impl IExpandCollapseProvider_Impl for ExpandCollapsePattern_Impl {
    fn Expand(&self) -> WinResult<()> {
        self.enqueue(true)
    }

    fn Collapse(&self) -> WinResult<()> {
        self.enqueue(false)
    }

    fn ExpandCollapseState(&self) -> WinResult<ExpandCollapseState> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let expanded = node.expanded().ok_or_else(not_supported)?;
        Ok(expand_collapse_state(expanded))
    }
}

/// 已提交数值范围的 RangeValue。
#[implement(IRangeValueProvider)]
struct RangeValuePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IRangeValueProvider_Impl for RangeValuePattern_Impl {
    fn SetValue(&self, val: f64) -> WinResult<()> {
        let (window, tree, index) = available_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        if range.read_only() {
            return Err(not_supported());
        }
        // provider 与 UI 线程共用同一次量化：先夹取与取整，再入队。
        let value = range
            .snap(val)
            .ok_or_else(|| Error::from_hresult(E_INVALIDARG))?;
        if !window.enqueue_node(UiAction::SetRangeValue {
            node: self.node,
            value,
        }) {
            return Err(element_not_available());
        }
        Ok(())
    }

    fn Value(&self) -> WinResult<f64> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        Ok(range.value())
    }

    fn IsReadOnly(&self) -> WinResult<BOOL> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        Ok(BOOL::from(range.read_only()))
    }

    fn Maximum(&self) -> WinResult<f64> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        Ok(range.max())
    }

    fn Minimum(&self) -> WinResult<f64> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        Ok(range.min())
    }

    fn LargeChange(&self) -> WinResult<f64> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        Ok(range.large_change())
    }

    fn SmallChange(&self) -> WinResult<f64> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let range = node.range_value().ok_or_else(not_supported)?;
        Ok(range.small_change())
    }
}

/// 把 provider 指针数组打包成 UIA 期望的 `VT_UNKNOWN` SAFEARRAY。
///
/// `SafeArrayPutElement` 对接口指针增加引用计数，数组交给 UIA 后由它释放；
/// 本地 `Vec` 的引用在返回时正常归还。
pub(super) fn safe_array_unknown(values: &[IUnknown]) -> WinResult<*mut SAFEARRAY> {
    // 安全：数组与索引都是本地值；创建的 SAFEARRAY 交给 UIA 持有。
    unsafe {
        let array = SafeArrayCreateVector(VT_UNKNOWN, 0, values.len() as u32);
        if array.is_null() {
            return Err(Error::from_hresult(
                windows::Win32::Foundation::E_OUTOFMEMORY,
            ));
        }
        for (position, value) in values.iter().enumerate() {
            let index = position as i32;
            // VT_UNKNOWN 元素存的是接口指针本身；`as_raw` 读出指针值，
            // SafeArrayPutElement 会为数组增加一个引用。
            if let Err(error) = SafeArrayPutElement(array, &index, Interface::as_raw(value)) {
                let _ = SafeArrayDestroy(array);
                return Err(error);
            }
        }
        Ok(array)
    }
}
