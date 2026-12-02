//! Grid/GridItem 与 Table/TableItem 的 UIA provider。
//!
//! Pattern 的存在性只来自发布树里已提交的结构：`table` 角色的节点暴露
//! Grid 与 Table，表格结构中的 `cell`/`rowheader`/`columnheader` 暴露
//! GridItem 与 TableItem。行列计数、位置与表头关联在发布时从同一棵快照
//! 派生一次；provider 每次调用都重新解析当前发布，不保留第二份网格状态。
//!
//! 窗口化 `For` 只挂载可见行，因此 Grid 的 RowCount 是声明的逻辑总行数，
//! 而 `GetItem` 只能解析已挂载的单元格：虚拟窗口外的行按元素不可用报告，
//! 不伪造没有 Node ID 的 provider。写操作不存在：UIA 的 Grid/Table pattern
//! 是只读契约，选择、展开与滚动继续走 SelectionItem、ExpandCollapse 与
//! ScrollItem 的 typed 动作队列。

use std::sync::Weak;

use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::UI::Accessibility::{
    IGridItemProvider, IGridItemProvider_Impl, IGridProvider, IGridProvider_Impl,
    IRawElementProviderSimple, ITableItemProvider, ITableItemProvider_Impl, ITableProvider,
    ITableProvider_Impl, RowOrColumnMajor, RowOrColumnMajor_RowMajor,
};
use windows::core::{IUnknown, Interface, Result as WinResult, implement};
use zenui_presentation::NodeId;

use super::{
    GridInfo, ProviderKey, WindowAccessibility, ZenProvider, element_not_available,
    invalid_operation, not_supported, patterns::safe_array_unknown, resolve_node,
};

/// 构造 Grid pattern provider。
pub(super) fn grid_provider(window: Weak<WindowAccessibility>, node: NodeId) -> IGridProvider {
    GridPattern { window, node }.into()
}

/// 构造 GridItem pattern provider。
pub(super) fn grid_item_provider(
    window: Weak<WindowAccessibility>,
    node: NodeId,
) -> IGridItemProvider {
    GridItemPattern { window, node }.into()
}

/// 构造 Table pattern provider。
pub(super) fn table_provider(window: Weak<WindowAccessibility>, node: NodeId) -> ITableProvider {
    TablePattern { window, node }.into()
}

/// 构造 TableItem pattern provider。
pub(super) fn table_item_provider(
    window: Weak<WindowAccessibility>,
    node: NodeId,
) -> ITableItemProvider {
    TableItemPattern { window, node }.into()
}

/// 把节点列表打包成 provider 数组；调用方已确认每个节点来自当前发布。
fn provider_array(
    window: &Weak<WindowAccessibility>,
    nodes: &[NodeId],
) -> WinResult<*mut SAFEARRAY> {
    let mut providers = Vec::with_capacity(nodes.len());
    for node in nodes {
        let provider: IRawElementProviderSimple = ZenProvider {
            window: window.clone(),
            key: ProviderKey::Node(*node),
        }
        .into();
        providers.push(
            provider
                .cast::<IUnknown>()
                .map_err(|_| element_not_available())?,
        );
    }
    safe_array_unknown(&providers)
}

/// 单个网格容器的行列结构。
#[implement(IGridProvider)]
struct GridPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl GridPattern {
    fn grid(&self) -> WinResult<GridInfo> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        node.grid().ok_or_else(not_supported)
    }
}

impl IGridProvider_Impl for GridPattern_Impl {
    fn GetItem(&self, row: i32, column: i32) -> WinResult<IRawElementProviderSimple> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let grid = node.grid().ok_or_else(not_supported)?;
        if row < 0 || column < 0 || row >= grid.row_count() || column >= grid.column_count() {
            return Err(invalid_operation());
        }
        // 虚拟窗口外的行没有节点；按元素不可用报告，不构造悬空 provider。
        let cell = tree
            .cell_at(self.node, row, column)
            .ok_or_else(element_not_available)?;
        let id = cell.node_id().ok_or_else(element_not_available)?;
        Ok(ZenProvider {
            window: self.window.clone(),
            key: ProviderKey::Node(id),
        }
        .into())
    }

    #[allow(non_snake_case)]
    fn RowCount(&self) -> WinResult<i32> {
        Ok(self.grid()?.row_count())
    }

    #[allow(non_snake_case)]
    fn ColumnCount(&self) -> WinResult<i32> {
        Ok(self.grid()?.column_count())
    }
}

/// 单元格在网格中的行列；跨度固定为 1。
#[implement(IGridItemProvider)]
struct GridItemPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl IGridItemProvider_Impl for GridItemPattern_Impl {
    fn Row(&self) -> WinResult<i32> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let item = node.grid_item().ok_or_else(not_supported)?;
        Ok(item.row())
    }

    fn Column(&self) -> WinResult<i32> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let item = node.grid_item().ok_or_else(not_supported)?;
        Ok(item.column())
    }

    fn RowSpan(&self) -> WinResult<i32> {
        Ok(1)
    }

    fn ColumnSpan(&self) -> WinResult<i32> {
        Ok(1)
    }

    fn ContainingGrid(&self) -> WinResult<IRawElementProviderSimple> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let item = node.grid_item().ok_or_else(not_supported)?;
        Ok(ZenProvider {
            window: self.window.clone(),
            key: ProviderKey::Node(item.grid()),
        }
        .into())
    }
}

/// 表格容器的表头与主序。
#[implement(ITableProvider)]
struct TablePattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl ITableProvider_Impl for TablePattern_Impl {
    fn GetRowHeaders(&self) -> WinResult<*mut SAFEARRAY> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let table = node.table().ok_or_else(not_supported)?;
        provider_array(&self.window, table.row_headers())
    }

    fn GetColumnHeaders(&self) -> WinResult<*mut SAFEARRAY> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let table = node.table().ok_or_else(not_supported)?;
        provider_array(&self.window, table.column_headers())
    }

    fn RowOrColumnMajor(&self) -> WinResult<RowOrColumnMajor> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        if node.table().is_none() {
            return Err(not_supported());
        }
        Ok(RowOrColumnMajor_RowMajor)
    }
}

/// 单元格关联的行头与列头。
#[implement(ITableItemProvider)]
struct TableItemPattern {
    window: Weak<WindowAccessibility>,
    node: NodeId,
}

impl TableItemPattern_Impl {
    fn headers(&self, column: bool) -> WinResult<*mut SAFEARRAY> {
        let (_, tree, index) = resolve_node(&self.window, self.node)?;
        let node = tree.node_at(index).ok_or_else(element_not_available)?;
        let item = node.table_item().ok_or_else(not_supported)?;
        let headers = if column {
            item.column_headers()
        } else {
            item.row_headers()
        };
        provider_array(&self.window, headers)
    }
}

impl ITableItemProvider_Impl for TableItemPattern_Impl {
    fn GetRowHeaderItems(&self) -> WinResult<*mut SAFEARRAY> {
        self.headers(false)
    }

    fn GetColumnHeaderItems(&self) -> WinResult<*mut SAFEARRAY> {
        self.headers(true)
    }
}
