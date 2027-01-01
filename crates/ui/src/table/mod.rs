//! 基础表格组件：表头、列、行选择、键盘导航与窗口化行渲染。
//!
//! [`Table`] 组合 C04 选择模型、C03 roving/typeahead 与 B06 窗口化 `For`：
//!
//! - 行来自调用方的通用行 Store；窗口化 `For` 只挂载可见行，行带声明完整
//!   行数，滚动、行窗口推进与卸载由 runtime 与宿主拥有。
//! - 表头行在正文滚动视口之外，因此始终可见；列宽与对齐固定，表头与正文
//!   共用同一份列定义，行之间的列边界一致。
//! - 选择按稳定行键保存；单选/多选、范围、全选、禁用跳过与受控值都来自
//!   行为层选择模型。行选择与 `active` 分开：方向键移动 active，Space 与
//!   指针手势改变选择。
//! - 正文滚动视口是可聚焦的组入口；行是 roving 目标，方向键在可见窗口内
//!   移动并聚焦行，PageUp/PageDown/Home/End 在目标行位于窗口外时交给宿主
//!   滚动正文。
//! - 表头单元发布 `columnheader`，正文单元发布 `cell`/`rowheader`；表格容器
//!   与行、单元格派生 UIA Table/Grid/DataItem/HeaderItem 结构、行列位置与
//!   表头关联。正文内容视图是 Selection 容器，行的 `selected` 状态投影为
//!   SelectionItem。
//!
//! ```rust,ignore
//! use zenui::model::Store;
//! use zenui::ui::{
//!     Table, TableColumn, TableOptions, TableRow, TableRowKey, TableSelection,
//! };
//!
//! let store = Store::new(TableRow::schema());
//! let _ = store.insert(TableRow::new(1_u64, ["INV-1042", "Northwind", "Paid"]));
//! let _ = store.insert(TableRow::new(2_u64, ["INV-1043", "Contoso", "Pending"]));
//! view! {
//!     <Table
//!         store={store}
//!         columns={vec![
//!             TableColumn::new("invoice", "Invoice").width(zenui::style::px(160.0)),
//!             TableColumn::new("customer", "Customer"),
//!             TableColumn::new("status", "Status"),
//!         ]}
//!         selected={TableSelection::none()}
//!         label="Invoices"
//!         options={TableOptions::new()}
//!         on_select={move |keys: Vec<TableRowKey>, _details| { let _ = keys; }}
//!         on_row_activate={move |key: TableRowKey| { let _ = key; }}
//!     />
//! }
//! ```

mod controller;
mod entry;
mod options;
mod render;

#[allow(unused_imports)]
pub use entry::TableColumnPin;
pub use entry::{TableColumn, TableColumnWidth, TableRow, TableRowKey};
pub use options::{TableActivate, TableOptions, TableSelection, TableSelectionChange};

#[allow(unused_imports)]
pub(crate) use entry::{AllTableRows, CELLS_FIELD, DISABLED_FIELD, row_text};

use zenui_macro::component;
// 组件签名在展开期被宏改写成配置根下的同名类型；这里的导入只服务源码
// 签名的可读性，实际解析由宏生成的路径完成。
#[allow(
    unused_imports,
    reason = "the component macro rewrites the signature to the configured macro root"
)]
use zenui_runtime::{MountPlan, MountResult, Read};

/// 表格行 Store 的规范句柄类型。
///
/// 用 [`TableRow::schema`] 构造 schema，再把 Store 交给 [`Table`]。Store 的
/// 提交由窗口化 `For` 观察：成员、顺序与行字段更新都能进入已提交界面。
pub type TableStore = zenui_core::model::Store<TableRow>;

/// 一张基础表格。
///
/// `columns` 至少一列且列键在表内唯一；`label` 是表格的辅助技术名称。
/// `selected` 同时接受非受控初值与 `Signal<Vec<TableRowKey>>` 受控值；单选
/// 模式下初值至多一个键。行数超过可见窗口时只挂载可见行，`options` 的
/// 行高与正文最大高度决定窗口几何。
///
/// 键盘矩阵：方向键移动 active 并聚焦可见行，PageUp/PageDown 按
/// [`TableOptions::page_size`] 移动，Home/End 到首/末行，Space 选择，Enter
/// 选择并激活，Ctrl+A 全选（多选），可打印字符 typeahead。禁用行不参与
/// 移动、typeahead、选择或激活。
#[component(root = ::zenui_runtime)]
pub fn Table(
    store: TableStore,
    columns: Vec<TableColumn>,
    selected: impl Into<TableSelection>,
    label: impl Into<Read<String>>,
    options: TableOptions,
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
