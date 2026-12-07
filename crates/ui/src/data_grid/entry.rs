//! 数据网格的公开值类型：排序列、列宽、列顺序、排序比较器与单元格编辑。
//!
//! 这些类型只携带数据或来源句柄：排序键以列键保存、列宽以列键映射、
//! 列顺序是稳定列键的排列，排序比较器接收整行快照。它们不读取 Store，
//! 也不持有界面状态；状态机与受控收敛在适配器里。

use std::cmp::Ordering;
use std::fmt;
use std::rc::Rc;

use zenui_behavior::kernel::ChangeDetails;
use zenui_runtime::Signal;
use zenui_style::Length;

use crate::table::{TableRow, TableRowKey};

/// 一个排序列的方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DataGridSortDirection {
    /// 升序。
    Ascending,
    /// 降序。
    Descending,
}

impl DataGridSortDirection {
    /// 反转方向。
    pub const fn flipped(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// 一个排序列：列键与方向。
///
/// 排序键序列按优先级排列：第一个键是主排序，后续键只在主排序相等时
/// 参与比较。未知列键在应用时被忽略。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataGridSortKey {
    column: String,
    direction: DataGridSortDirection,
}

impl DataGridSortKey {
    /// 用列键与方向构造。
    pub fn new(column: impl Into<String>, direction: DataGridSortDirection) -> Self {
        Self {
            column: column.into(),
            direction,
        }
    }

    /// 升序键。
    pub fn ascending(column: impl Into<String>) -> Self {
        Self::new(column, DataGridSortDirection::Ascending)
    }

    /// 降序键。
    pub fn descending(column: impl Into<String>) -> Self {
        Self::new(column, DataGridSortDirection::Descending)
    }

    /// 列键。
    pub fn column(&self) -> &str {
        &self.column
    }

    /// 排序方向。
    pub const fn direction(&self) -> DataGridSortDirection {
        self.direction
    }
}

/// 排序值来源。
///
/// `Uncontrolled` 由组件持有初值并提交表头手势；`Controlled` 的 signal 是
/// 唯一权威，表头手势只经 [`DataGridOptions::on_sort_change`](super::DataGridOptions::on_sort_change)
/// 提案。空序列表示不排序：组件按 Store 当前顺序显示，并把它当作调用方的
/// 预排序契约。
#[derive(Clone, Debug)]
pub enum DataGridSort {
    /// 组件持有排序值。
    Uncontrolled(Vec<DataGridSortKey>),
    /// 外部 signal 是排序值权威。
    Controlled(Signal<Vec<DataGridSortKey>>),
}

impl DataGridSort {
    /// 不排序的非受控初值。
    pub const fn none() -> Self {
        Self::Uncontrolled(Vec::new())
    }

    /// 单列升序的非受控初值。
    pub fn ascending(column: impl Into<String>) -> Self {
        Self::Uncontrolled(vec![DataGridSortKey::ascending(column)])
    }

    pub(crate) fn initial(&self) -> Vec<DataGridSortKey> {
        match self {
            Self::Uncontrolled(keys) => keys.clone(),
            Self::Controlled(signal) => signal.get(),
        }
    }

    pub(crate) fn controlled(&self) -> Option<Signal<Vec<DataGridSortKey>>> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(signal) => Some(*signal),
        }
    }
}

impl Default for DataGridSort {
    fn default() -> Self {
        Self::none()
    }
}

impl From<Vec<DataGridSortKey>> for DataGridSort {
    fn from(keys: Vec<DataGridSortKey>) -> Self {
        Self::Uncontrolled(keys)
    }
}

impl<const N: usize> From<[DataGridSortKey; N]> for DataGridSort {
    fn from(keys: [DataGridSortKey; N]) -> Self {
        Self::Uncontrolled(keys.into_iter().collect())
    }
}

impl From<Signal<Vec<DataGridSortKey>>> for DataGridSort {
    fn from(signal: Signal<Vec<DataGridSortKey>>) -> Self {
        Self::Controlled(signal)
    }
}

/// 排序变化回调：表头手势产生的完整排序键序列。
///
/// 排序变化回调：收到新的排序键列表与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct DataGridSortChange(Rc<dyn Fn(Vec<DataGridSortKey>, ChangeDetails)>);

impl DataGridSortChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Vec<DataGridSortKey>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, keys: Vec<DataGridSortKey>, details: ChangeDetails) {
        (self.0)(keys, details);
    }
}

impl<F: Fn(Vec<DataGridSortKey>, ChangeDetails) + 'static> From<F> for DataGridSortChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DataGridSortChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DataGridSortChange")
    }
}

/// 列宽来源的受控/非受控包装。
///
/// 非受控初值覆盖列定义里的宽度；受控 signal 是唯一权威。缺失的列键沿用
/// 列定义宽度，未知键被忽略。
#[derive(Clone, Debug)]
pub enum DataGridWidths {
    /// 组件持有宽度值。
    Uncontrolled(DataGridColumnWidths),
    /// 外部 signal 是宽度权威。
    Controlled(Signal<DataGridColumnWidths>),
}

impl DataGridWidths {
    pub(crate) fn initial(&self) -> DataGridColumnWidths {
        match self {
            Self::Uncontrolled(widths) => widths.clone(),
            Self::Controlled(signal) => signal.get(),
        }
    }

    pub(crate) fn controlled(&self) -> Option<Signal<DataGridColumnWidths>> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(signal) => Some(*signal),
        }
    }
}

impl Default for DataGridWidths {
    fn default() -> Self {
        Self::Uncontrolled(DataGridColumnWidths::new())
    }
}

impl From<DataGridColumnWidths> for DataGridWidths {
    fn from(widths: DataGridColumnWidths) -> Self {
        Self::Uncontrolled(widths)
    }
}

impl From<Signal<DataGridColumnWidths>> for DataGridWidths {
    fn from(signal: Signal<DataGridColumnWidths>) -> Self {
        Self::Controlled(signal)
    }
}

impl From<Vec<(String, Length)>> for DataGridWidths {
    fn from(widths: Vec<(String, Length)>) -> Self {
        Self::Uncontrolled(widths.into_iter().collect())
    }
}

impl<const N: usize> From<[(String, Length); N]> for DataGridWidths {
    fn from(widths: [(String, Length); N]) -> Self {
        Self::Uncontrolled(widths.into_iter().collect())
    }
}

impl From<Vec<(&'static str, Length)>> for DataGridWidths {
    fn from(widths: Vec<(&'static str, Length)>) -> Self {
        Self::Uncontrolled(
            widths
                .into_iter()
                .map(|(key, width)| (key.to_owned(), width))
                .collect(),
        )
    }
}

/// 按列键保存的列宽集合。
///
/// 顺序不参与语义：同一列键的重复条目以第一次出现为准。宽度是逻辑长度；
/// 数据网格要求列定义使用逻辑点宽度，解析时按列定义裁剪到最小/最大宽度。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataGridColumnWidths {
    entries: Vec<(String, Length)>,
}

impl DataGridColumnWidths {
    /// 空集合。
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// 添加或替换一列的宽度；未知列键在应用时被忽略。
    #[must_use]
    pub fn with(mut self, column: impl Into<String>, width: Length) -> Self {
        let column = column.into();
        if let Some(entry) = self.entries.iter_mut().find(|(key, _)| *key == column) {
            entry.1 = width;
        } else {
            self.entries.push((column, width));
        }
        self
    }

    /// 一列的宽度；未知列键返回 `None`。
    pub fn get(&self, column: &str) -> Option<Length> {
        self.entries
            .iter()
            .find(|(key, _)| key == column)
            .map(|(_, width)| *width)
    }

    /// 条目数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否没有条目。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl FromIterator<(String, Length)> for DataGridColumnWidths {
    fn from_iter<T: IntoIterator<Item = (String, Length)>>(iter: T) -> Self {
        let mut widths = Self::new();
        for (column, width) in iter {
            widths = widths.with(column, width);
        }
        widths
    }
}

impl From<Vec<(String, Length)>> for DataGridColumnWidths {
    fn from(entries: Vec<(String, Length)>) -> Self {
        entries.into_iter().collect()
    }
}

impl<const N: usize> From<[(String, Length); N]> for DataGridColumnWidths {
    fn from(entries: [(String, Length); N]) -> Self {
        entries.into_iter().collect()
    }
}

/// 列宽回调的共享签名；公开构造只经 [`DataGridWidthChange`]。
type WidthHandler = dyn Fn(&str, Length, ChangeDetails);

/// 列宽变化回调：列键、夹取后的新宽度与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct DataGridWidthChange(Rc<WidthHandler>);

impl DataGridWidthChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&str, Length, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, column: &str, width: Length, details: ChangeDetails) {
        (self.0)(column, width, details);
    }
}

impl<F: Fn(&str, Length, ChangeDetails) + 'static> From<F> for DataGridWidthChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DataGridWidthChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DataGridWidthChange")
    }
}

/// 列顺序来源。
///
/// 值是一组稳定列键；挂载与每次读取都会规整为全部列的一个排列：未知键
/// 被忽略、重复键保留第一次出现、缺少的列按定义顺序补到末尾，然后按固定
/// 侧稳定分组（起始固定、未固定、结束固定）。数据网格的手势只会在同一
/// 固定组内移动列。
#[derive(Clone, Debug)]
pub enum DataGridColumnOrder {
    /// 组件持有列顺序。
    Uncontrolled(Vec<String>),
    /// 外部 signal 是列顺序权威。
    Controlled(Signal<Vec<String>>),
}

impl DataGridColumnOrder {
    pub(crate) fn initial(&self) -> Vec<String> {
        match self {
            Self::Uncontrolled(order) => order.clone(),
            Self::Controlled(signal) => signal.get(),
        }
    }

    pub(crate) fn controlled(&self) -> Option<Signal<Vec<String>>> {
        match self {
            Self::Uncontrolled(_) => None,
            Self::Controlled(signal) => Some(*signal),
        }
    }
}

impl Default for DataGridColumnOrder {
    fn default() -> Self {
        Self::Uncontrolled(Vec::new())
    }
}

impl From<Vec<String>> for DataGridColumnOrder {
    fn from(order: Vec<String>) -> Self {
        Self::Uncontrolled(order)
    }
}

impl From<Vec<&'static str>> for DataGridColumnOrder {
    fn from(order: Vec<&'static str>) -> Self {
        Self::Uncontrolled(order.into_iter().map(str::to_owned).collect())
    }
}

impl<const N: usize> From<[&'static str; N]> for DataGridColumnOrder {
    fn from(order: [&'static str; N]) -> Self {
        Self::Uncontrolled(order.into_iter().map(str::to_owned).collect())
    }
}

impl From<Signal<Vec<String>>> for DataGridColumnOrder {
    fn from(signal: Signal<Vec<String>>) -> Self {
        Self::Controlled(signal)
    }
}

/// 列顺序变化回调：提交或提案的完整视觉顺序与变更细节。
///
/// 在非受控提交与受控提案生效之前调用；调用 [`ChangeDetails::cancel`] 在
/// 非受控模式下阻止提交，在受控模式下撤回本次提案。
#[derive(Clone)]
pub struct DataGridOrderChange(Rc<dyn Fn(Vec<String>, ChangeDetails)>);

impl DataGridOrderChange {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(Vec<String>, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, order: Vec<String>, details: ChangeDetails) {
        (self.0)(order, details);
    }
}

impl<F: Fn(Vec<String>, ChangeDetails) + 'static> From<F> for DataGridOrderChange {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DataGridOrderChange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DataGridOrderChange")
    }
}

/// 排序比较器的共享签名；公开构造只经 [`DataGridCompare`]。
type CompareHandler = dyn Fn(&str, &TableRow, &TableRow) -> Ordering;

/// 排序比较器：列键与两行的完整快照。
///
/// 只在比较器对应的列参与排序时调用；不等性按 [`Ordering`] 表达。默认
/// 比较器把该列的单元格文本 trim 后按 Unicode 小写逐字比较。
#[derive(Clone)]
pub struct DataGridCompare(Rc<CompareHandler>);

impl DataGridCompare {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(&str, &TableRow, &TableRow) -> Ordering + 'static) -> Self {
        Self(Rc::new(handler))
    }

    pub(crate) fn call(&self, column: &str, left: &TableRow, right: &TableRow) -> Ordering {
        (self.0)(column, left, right)
    }
}

impl<F: Fn(&str, &TableRow, &TableRow) -> Ordering + 'static> From<F> for DataGridCompare {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DataGridCompare {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DataGridCompare")
    }
}

/// 一次提交的单元格编辑。
///
/// `previous` 是编辑开始时的单元格文本，`value` 是提交文本；提交文本与
/// `previous` 相同的手势不回调。列键是列的稳定业务身份，不是视觉位置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataGridCellEdit {
    row: TableRowKey,
    column: String,
    previous: String,
    value: String,
}

impl DataGridCellEdit {
    pub(crate) fn new(
        row: TableRowKey,
        column: impl Into<String>,
        previous: impl Into<String>,
        value: impl Into<String>,
    ) -> Self {
        Self {
            row,
            column: column.into(),
            previous: previous.into(),
            value: value.into(),
        }
    }

    /// 被编辑行的稳定键。
    pub const fn row(&self) -> TableRowKey {
        self.row
    }

    /// 被编辑列的稳定键。
    pub fn column(&self) -> &str {
        &self.column
    }

    /// 编辑开始时的文本。
    pub fn previous(&self) -> &str {
        &self.previous
    }

    /// 提交文本。
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// 单元格编辑的提交回调。
///
/// 在写回 Store 之前调用；调用 [`ChangeDetails::cancel`] 在 `Store` 策略下
/// 阻止写回，在 `Proposal` 策略下撤回本次提案。取消编辑、未改变文本与被拒绝
/// 的编辑入口不调用。
#[derive(Clone)]
pub struct DataGridEditHandler(Rc<dyn Fn(DataGridCellEdit, ChangeDetails)>);

impl DataGridEditHandler {
    /// 从可重复调用的闭包构造。
    pub fn new(handler: impl Fn(DataGridCellEdit, ChangeDetails) + 'static) -> Self {
        Self(Rc::new(handler))
    }

    /// 什么都不做的回调。
    pub fn none() -> Self {
        Self::new(|_edit, _details| {})
    }

    pub(crate) fn call(&self, edit: DataGridCellEdit, details: ChangeDetails) {
        (self.0)(edit, details);
    }
}

impl<F: Fn(DataGridCellEdit, ChangeDetails) + 'static> From<F> for DataGridEditHandler {
    fn from(handler: F) -> Self {
        Self::new(handler)
    }
}

impl fmt::Debug for DataGridEditHandler {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("DataGridEditHandler")
    }
}
