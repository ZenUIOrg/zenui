//! 数据网格：在基础表格之上增加排序、列宽调整、列重排、固定列、单元格
//! 编辑、二维键盘导航与行/列双向虚拟化。
//!
//! [`DataGrid`] 复用基础表格的 Store 行模型、C04 选择、C03 roving/typeahead
//! 与窗口化 `For`，并在其上组合：
//!
//! - **排序**：排序键是列键与方向的有序序列，受控/非受控；多列排序按优先
//!   级稳定比较，Shift+表头激活把列追加为次要键。组件把推导出的显示顺序
//!   写回 Store 顺序，Store 始终是行顺序的唯一权威；空排序键表示调用方的
//!   预排序契约。排序列头通过 `sort` 语义报告方向，Windows 宿主把它映射为
//!   UIA HeaderItem 的 `ItemStatus`。
//! - **列宽**：固定列表头尾部的分隔条可用指针拖动；表头获得焦点后
//!   Ctrl+左右调整。宽度按列定义的最小/最大宽度夹取，受控来源是唯一权威。
//! - **列顺序与固定**：表头拖拽或 Alt+左右在固定组内移动列；固定列总在
//!   视觉起始/结束边，且不随水平列窗口卸载。
//! - **编辑**：双击、Enter 或 F2 进入编辑；Enter/失焦提交，Escape 取消并
//!   恢复单元格焦点。`Store` 策略写回行 Store，`Proposal` 策略只通知应用。
//! - **二维导航与虚拟化**：方向键在单元格之间移动，Home/End 到行首/行尾，
//!   Ctrl+Home/End 到网格首/末格；固定列始终挂载，未固定列按显式窗口
//!   （可见列加末尾一列缓冲）挂载，水平滚轮或 Shift+滚轮推进窗口。焦点
//!   按槽位跟随活动单元格，列重排与窗口推进不会把焦点留在已卸载的列上。
//! - **辅助功能**：表头与正文共用一份视觉列序；单元格声明逻辑列号，表格
//!   容器声明总列数，因此窗口化只挂载部分列时 UIA Grid/Table 的列数与列
//!   位置仍对应完整视觉顺序。行选择保持 Selection/SelectionItem。
//!
//! 水平轴由组件拥有（离散列窗口），因为引擎没有粘性列与滚动偏移回读；
//! 垂直轴仍是宿主拥有的滚动容器，行窗口由行带派生。
//!
//! ```rust,ignore
//! use zenui::model::Store;
//! use zenui::ui::{
//!     DataGrid, DataGridOptions, TableColumn, TableRow, TableRowKey, TableSelection,
//! };
//!
//! let store = Store::new(TableRow::schema());
//! let _ = store.insert(TableRow::new(1_u64, ["INV-1042", "Northwind", "Paid"]));
//! let _ = store.insert(TableRow::new(2_u64, ["INV-1043", "Contoso", "Pending"]));
//! view! {
//!     <DataGrid
//!         store={store}
//!         columns={vec![
//!             TableColumn::new("invoice", "Invoice")
//!                 .width(zenui::style::px(160.0))
//!                 .row_header(true)
//!                 .pin_start(),
//!             TableColumn::new("customer", "Customer")
//!                 .width(zenui::style::px(180.0))
//!                 .sortable(true)
//!                 .resizable(true)
//!                 .editable(true),
//!             TableColumn::new("status", "Status").width(zenui::style::px(120.0)),
//!         ]}
//!         selected={TableSelection::none()}
//!         label="Invoices"
//!         options={DataGridOptions::new()
//!             .sort(zenui::ui::DataGridSort::ascending("customer"))
//!             .column_window(6)}
//!         on_select={move |keys: Vec<TableRowKey>, _details| { let _ = keys; }}
//!         on_row_activate={move |key: TableRowKey| { let _ = key; }}
//!     />
//! }
//! ```

mod columns;
mod controller;
mod entry;
mod options;
mod render;
mod sort;

pub use entry::{
    DataGridCellEdit, DataGridColumnOrder, DataGridColumnWidths, DataGridCompare,
    DataGridEditHandler, DataGridOrderChange, DataGridSort, DataGridSortChange,
    DataGridSortDirection, DataGridSortKey, DataGridWidthChange, DataGridWidths,
};
pub use options::{DataGridEditMode, DataGridOptions};

use zenui_macro::component;
use zenui_runtime::Read;
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult};

use crate::table::{
    TableActivate, TableColumn, TableRowKey, TableSelection, TableSelectionChange, TableStore,
};

/// 一张支持排序、列宽、列重排、固定列与单元格编辑的数据网格。
///
/// `columns` 至少一列且列键唯一；每一列都必须用 `.width(px(..))` 声明正的
/// 逻辑点固定宽度（列宽调整与列窗口需要确定的像素几何）。`selected` 仍是
/// 行选择的受控/非受控值；`options` 携带排序、列宽、列顺序、编辑策略与
/// 高级回调。`label` 是网格的辅助技术名称。
///
/// 键盘矩阵：方向键在单元格间移动（上下跳过禁用行，左右按视觉列序并在
/// RTL 下镜像），Home/End 到行首/行尾，Ctrl+Home/End 到网格首/末格，
/// PageUp/PageDown 按 `page_size` 移动行，Space 选择行，Enter 开始编辑或
/// 激活行，F2 开始编辑，Ctrl+A 多选全选，可打印字符 typeahead。表头获得
/// 焦点时：Enter/Space 循环排序（Shift 追加为次要键），Alt+左右在固定组内
/// 重排列，Ctrl+左右调整列宽，上下回到正文。
#[component(root = ::zenui_runtime)]
pub fn DataGrid(
    store: TableStore,
    columns: Vec<TableColumn>,
    selected: impl Into<TableSelection>,
    label: impl Into<Read<String>>,
    options: DataGridOptions,
    on_select: impl Into<TableSelectionChange>,
    on_row_activate: impl Into<TableActivate>,
) -> MountResult<MountPlan> {
    let inner = controller::mount(
        store,
        columns,
        selected.into(),
        label.into(),
        options,
        on_select.into(),
        on_row_activate.into(),
    )?;
    Ok(MountPlan::new(vec![render::plan(&inner)]))
}

/// 数据网格行键的规范类型别名；与基础表格共享同一个稳定键。
pub type DataGridRowKey = TableRowKey;
